//! Backup and restore of the user's own data.
//!
//! One JSON file, split into the six sections the dialog offers (`KINDS`), so a copy can be made
//! without the credentials in it, and restored a section at a time. Caches are never in it: stream
//! URLs, lyrics, YouTube playlist contents, Spotify import matches and the index of the user's own
//! files all rebuild themselves, and the karaoke models are gigabytes.
//!
//! `format` and `version` come first and are checked first: a file from a later release is refused
//! rather than half understood. Every section is optional, and a section the file lacks is never
//! touched on restore, which is what makes restoring one of them safe.
//!
//! Each front-end keeps preferences of its own beside the shared ones. The Tauri app's webview
//! keeps them in localStorage (theme, appearance, the `limusic:personal` grid), which only the SPA
//! can read, so it hands them in as `web` on export and writes `Restored::web` back on restore. The
//! native app keeps its own as `native_` rows in the same database, carried as `native`. Either map
//! is absent from a file made where that front-end never ran, and an absent map leaves that
//! front-end's preferences alone on restore.

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::{now_secs, Db};

pub const FORMAT: &str = "limusic-backup";
/// The newest file this build reads. A file is written at 1 whenever it can be: only one whose
/// Settings lack the webview's map is a 2, which a build before optional maps would read as an
/// empty map and wipe the webview's look with, so it refuses it as too new instead.
pub const VERSION: u32 = 2;
pub const AUTO_WEB_PREFS_KEY: &str = "auto_backup_web_prefs";

/// `keys` out of a WebKit localStorage file, as the web app read them back: one SQLite table, its
/// values UTF-16. Read only, so the webview's own copy is never touched.
pub fn webkit_storage(file: &Path, keys: &[&str]) -> rusqlite::Result<BTreeMap<String, String>> {
    let conn = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = conn.prepare("SELECT value FROM ItemTable WHERE key = ?1")?;
    let mut out = BTreeMap::new();
    for key in keys {
        let value = stmt.query_row([key], |r| r.get::<_, Vec<u8>>(0)).optional()?;
        let Some(value) = value else { continue };
        let units: Vec<u16> =
            value.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        if let Ok(value) = String::from_utf16(&units) {
            out.insert((*key).to_owned(), value);
        }
    }
    Ok(out)
}

/// Settings the Tauri app's webview is allowed to read *and write*. Session/auth material
/// (`session_cookie`, `selected_identity_json`, `data_sync_id`, `account_json`,
/// `account_selection_pending`, `visitor_data`) and internal blobs (`queue_json`, `queue_index`,
/// `queue_position`) never cross into the webview: they'd otherwise ship the login credential to
/// the renderer on every open, and the webview can't overwrite them either. Every one of them but
/// those in `CONNECTION_KEYS` and `LOCAL_ONLY_KEYS` is a preference a backup carries.
pub const UI_SETTINGS: [&str; 37] = [
    "volume",
    "proxy",
    "quality",
    "normalize_volume",
    "enable_history",
    "disabled_stream_clients",
    "discord_rpc",
    "discord_rpc_config",
    "close_to_tray",
    "track_notifications",
    "track_notifications_focused",
    "play_on_start",
    "autostart",
    "start_minimized",
    "autoplay",
    "hide_videos",
    "prevent_duplicates",
    "auto_pause_other_audio",
    "update_banner",
    "update_channel",
    "lyrics_providers",
    "lyrics_prefer_words",
    "music_videos",
    "videos_first",
    "ambient_light",
    "skip_offtopic",
    "sticky_shuffle",
    "shuffle_whole_queue",
    "system_titlebar",
    "lastfm_primary_artist",
    "lastfm_primary_strict",
    "lastfm_config",
    "crossfade",
    "crossfade_secs",
    "crossfade_manual",
    "crossfade_skip_album",
    "locale",
];

/// The native app's own preferences (`native/`), its counterpart of the webview's localStorage:
/// carried as `SettingsPart::native`. An allow list like the rest, so a row it adds later is
/// neither carried nor deleted until it is named here; `native/` has a test that fails on any
/// `native_` key named in neither this list nor `NATIVE_INTERNAL_KEYS`.
pub const NATIVE_KEYS: [&str; 84] = [
    "native_friends_notify",
    "native_ai_filter",
    "native_ai_marked",
    "native_ai_allowed",
    "native_theme",
    "native_mode",
    "native_accent",
    "native_hue",
    "native_radius",
    "native_font_sans",
    "native_font_heading",
    "native_artwork_accent",
    "native_wallpaper_palette",
    "native_tabbed_player",
    "native_classic_player",
    "native_player_album",
    "native_cover_lyric",
    "native_cover_lyric_romanized",
    "native_empty_click_player",
    "native_open_player_on_play",
    "native_artwork_background",
    "native_blur_playlist_header",
    "native_now_playing_pill",
    "native_lyrics_size",
    "native_lyrics_romanized",
    "native_lyrics_translated",
    "native_translate",
    "native_translate_to",
    "native_lyrics_translation_words",
    "native_lyrics_fill",
    "native_lyrics_accent",
    "native_lyrics_guess",
    "native_lyrics_anim",
    "native_lyrics_anim_strength",
    "native_lyrics_glow",
    "native_lyrics_editor_speed",
    "native_lyrics_editor_offset",
    "native_lyrics_editor_readings",
    "native_track_columns",
    "native_playlist_sort",
    "native_new_playlist_where",
    "native_effect_presets",
    "native_lt_name",
    crate::listentogether::FACE_KEY,
    "native_bar_docked",
    "native_sidebar_folded",
    "native_sidebar_pins",
    "native_sidebar_sort",
    "native_sidebar_own",
    "native_sidebar_shut",
    "native_hide_liked",
    "native_hide_on_repeat",
    "native_sidebar_folders_open",
    "native_sidebar_order",
    "native_sidebar_shown",
    "native_sidebar_hidden",
    "native_topbar",
    "native_theater_lyrics",
    "native_theater_queue",
    "native_theater_clock",
    "native_theater_clock_side",
    "native_theater_clock_format",
    "native_library_view",
    "native_see_all_view",
    "native_see_all_sort",
    "native_folder_view",
    "native_folder_sort",
    "native_library_sort_albums",
    "native_library_sort_artists",
    "native_library_sort_playlists",
    "native_library_sort_subscriptions",
    "native_library_sort_uploads",
    "native_mini_position",
    "native_hotkeys",
    "native_hotkey_osd",
    "native_app_keys",
    "native_zoom",
    "native_home",
    "native_skip_back",
    "native_skip_forward",
    "native_playlist_suggestions_hidden",
    "native_saved",
    "native_shortcuts",
    "native_folders",
];

/// The native app's rows that are where it got to or a cache, never carried: recent searches and
/// plays, the last playlist saved to, the queue's remembered pictures, the mood tiles' pictures,
/// the version it last ran as, the sound output picked, which names this computer's hardware,
/// which app takes the classic app's launches and from where (D119), a path on this computer,
/// whether it ran well enough here to retire the classic app (Windows), when it took over the
/// Tauri app's look on this profile (D120), when the AI filter last checked its lists, and which
/// picked app icon this computer's shortcuts were given.
pub const NATIVE_INTERNAL_KEYS: [&str; 19] = [
    // The keys for the listener's own AI and where they are sent: never in a copy.
    "native_translate_with",
    "native_translate_ai",
    "native_ai_checked_at",
    "native_front",
    "native_exe",
    "native_ran",
    "native_recents",
    "native_recent_searches",
    "native_recent_faces",
    "native_last_playlist",
    "native_queue_art",
    "native_mood_art",
    "native_last_version",
    "native_audio_device",
    // How far these speakers lag.
    "native_lyrics_delay",
    "native_classic_carried",
    "native_classic_lyrics_carried",
    "native_app_icon_worn",
    "native_window",
];

/// The six things the dialog offers, in its order. These strings cross the Tauri boundary, so the
/// UI ticks exactly these.
pub const KINDS: [&str; 6] =
    ["settings", "playlists", "history", "connections", "friends", "credentials"];

/// Settings rows that are a preference but that only Rust writes, so `UI_SETTINGS` does not name
/// them: the Shortcuts, the blocked artists, the local folders, where the mini player sits, the
/// Listen Together options, the equalizer and its presets, and the karaoke setup.
const PREFERENCE_KEYS: [&str; 14] = [
    "global_hotkeys",
    "equalizer",
    "equalizer_presets",
    "blocked_artists",
    "local_folders",
    "mini_compact",
    "mini_position",
    "karaoke_model",
    "karaoke_device",
    "karaoke_cache_limit_mb",
    crate::state::KARAOKE_VOCALS,
    "lt_auto_admit",
    crate::listentogether::CONTROL_KEY,
    crate::listentogether::FRIENDS_CONTROL_KEY,
];

/// Settings rows that are neither a preference nor a way into an account: caches and markers a copy
/// has no business carrying. `potoken_session` is a YouTube attestation that expires in about
/// twelve hours, `lyrics_boidu` and `local_scan_version` are one-shot migration markers, `live_video`
/// and the queue are where this session got to, the import rows are a running throttle, and the
/// playlist index rows say when the mirror of the user's YouTube playlists last synced. Named here
/// so a test holds `is_preference` to it: the allow list keeps them out on its own.
#[cfg(test)]
const INTERNAL_KEYS: [&str; 11] = [
    "potoken_session",
    "lyrics_boidu",
    "local_scan_version",
    "import_cooldown_until",
    "import_search_budget",
    "playlist_index_readonly",
    "playlist_index_synced_at_v2",
    "live_video",
    "queue_json",
    "queue_index",
    "queue_position",
];

/// Settings rows that are a signed-in service rather than a preference. The way into them is in
/// `CREDENTIAL_KEYS`, so a connections-only copy names the account without carrying the secret.
const CONNECTION_KEYS: [&str; 7] = [
    "lastfm_username",
    "listenbrainz_url",
    "listenbrainz_username",
    "limusic_handle",
    "limusic_anonymous",
    "discord_rpc_config",
    "lt_server_url",
];

/// Settings rows that are a way back into an account. `active_account` is the pointer into the
/// `accounts` rows, which are cookies themselves.
/// `account_selection_pending` goes with them because it belongs to the identity: the app clears
/// it together with the others (`Db::clear_auth_identity`), and a stale one would hold back the
/// restored account's channel. `device_link` is in no section: its device id names this computer
/// to the others, and a second computer restored from the file joined as this one, so neither
/// listed the other (#1010).
/// `friends` is a key too, with a section of its own: it opens that profile and nothing else, and a
/// copy without it loses everybody in it with the machine.
const CREDENTIAL_KEYS: [&str; 10] = [
    "session_cookie",
    "selected_identity_json",
    "data_sync_id",
    "account_json",
    "visitor_data",
    "active_account",
    "lastfm_session_key",
    "listenbrainz_token",
    "limusic_token",
    "account_selection_pending",
];

/// A preference that stays on this machine: `proxy` is the address this install reaches the network
/// through, free text that can hold `user:pass@` (see where `lib.rs` reads it), so the section the
/// dialog presents as the safe one never has a password in it. `autostart` mirrors the OS login
/// entry, which only `set_setting` writes: restoring the row alone would leave the two disagreeing.
const LOCAL_ONLY_KEYS: [&str; 2] = ["proxy", "autostart"];

/// Whether a settings row is a preference, and so belongs to the Settings section: an allow list,
/// not a deny list, so a row a later release adds is neither carried by a copy nor deleted by a
/// restore, and a secret cannot join one by being written to a new key.
fn is_preference(key: &str) -> bool {
    (UI_SETTINGS.contains(&key) || PREFERENCE_KEYS.contains(&key))
        && !CONNECTION_KEYS.contains(&key)
        && !CREDENTIAL_KEYS.contains(&key)
        && !LOCAL_ONLY_KEYS.contains(&key)
}

/// Every preference this release knows, which is what a settings restore clears before writing the
/// file's: one the file lacks goes back to its default, as the rest of a restore replaces rather
/// than merges.
fn preference_keys() -> impl Iterator<Item = &'static str> {
    UI_SETTINGS.iter().chain(PREFERENCE_KEYS.iter()).copied().filter(|k| is_preference(k))
}

/// One file. An absent section is what a tick in the dialog left out.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Backup {
    pub format: String,
    pub version: u32,
    pub app_version: String,
    pub exported_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlists: Option<PlaylistsPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<BTreeMap<String, String>>,
    /// The [`crate::friends::SETTING`] row. Absent without a profile, whatever was ticked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub friends: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credentials: Option<CredentialsPart>,
}

/// Preferences, and each front-end's own: `None` where that front-end never ran.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsPart {
    pub values: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistsPart {
    pub playlists: Vec<PlaylistRow>,
    pub tracks: Vec<PlaylistTrackRow>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryPart {
    pub listens: Vec<ListenRow>,
    pub songs: Vec<SongRow>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CredentialsPart {
    pub values: BTreeMap<String, String>,
    pub accounts: Vec<AccountRow>,
}

/// One row of `local_playlists`. The id is kept because the tracks below it, a Shortcut and a
/// sidebar pin all name the playlist by it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistRow {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistTrackRow {
    pub id: i64,
    pub playlist_id: i64,
    pub video_id: String,
    pub song_json: String,
    pub added_at: i64,
    pub pos: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListenRow {
    pub id: i64,
    pub video_id: String,
    pub played_at: i64,
    pub secs: i64,
    /// The linked device a play came from, '' for this one. Absent in files from before sync.
    #[serde(default)]
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongRow {
    pub video_id: String,
    pub song_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRow {
    pub id: String,
    pub session_cookie: String,
    pub data_sync_id: Option<String>,
    pub selected_identity_json: Option<String>,
    pub account_json: Option<String>,
    pub visitor_data: Option<String>,
    pub added_at: i64,
}

/// How much one file holds, section by section. Numbers only, so the UI words them in the user's
/// language.
#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub settings: usize,
    pub web: usize,
    pub playlists: usize,
    pub playlist_tracks: usize,
    pub plays: usize,
    pub songs: usize,
    pub connections: usize,
    pub credentials: usize,
    pub accounts: usize,
}

impl Backup {
    fn counts(&self) -> Counts {
        let mut c = Counts::default();
        if let Some(s) = &self.settings {
            c.settings = s.values.len();
            c.web = s.web.as_ref().map_or(0, BTreeMap::len)
                + s.native.as_ref().map_or(0, BTreeMap::len);
        }
        if let Some(p) = &self.playlists {
            c.playlists = p.playlists.len();
            c.playlist_tracks = p.tracks.len();
        }
        if let Some(h) = &self.history {
            c.plays = h.listens.len();
            c.songs = h.songs.len();
        }
        if let Some(v) = &self.connections {
            c.connections = v.len();
        }
        if let Some(cr) = &self.credentials {
            c.credentials = cr.values.len();
            c.accounts = cr.accounts.len();
        }
        c
    }

    fn present(&self) -> Vec<&'static str> {
        let has = |k: &str| match k {
            "settings" => self.settings.is_some(),
            "playlists" => self.playlists.is_some(),
            "history" => self.history.is_some(),
            "connections" => self.connections.is_some(),
            "friends" => self.friends.is_some(),
            "credentials" => self.credentials.is_some(),
            _ => false,
        };
        KINDS.into_iter().filter(|k| has(k)).collect()
    }
}

#[derive(Debug, Serialize)]
pub struct Manifest {
    pub app_version: String,
    pub exported_at: i64,
    pub version: u32,
    /// The sections this file has, in `KINDS` order.
    pub present: Vec<&'static str>,
    pub counts: Counts,
}

#[derive(Debug, Default, Serialize)]
pub struct Restored {
    /// The webview preferences to write back, and `None` when Settings was not among the restored
    /// sections or the file carries none, which is not the same as a settings section that carries
    /// an empty set.
    pub web: Option<BTreeMap<String, String>>,
    pub counts: Counts,
}

/// The sections `kinds` names, read out of the live database. `web` is the webview's preferences,
/// `None` when the caller has no webview and no copy of them.
pub fn export(
    db: &Db,
    kinds: &[String],
    web: Option<BTreeMap<String, String>>,
) -> Result<Backup, String> {
    let want = |k: &str| kinds.iter().any(|x| x == k);
    db.in_transaction(|conn| {
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let all = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        let mut b = Backup {
            format: FORMAT.into(),
            version: 1,
            app_version: env!("CARGO_PKG_VERSION").into(),
            exported_at: now_secs(),
            ..Default::default()
        };
        if want("settings") {
            let native = settings_of(&all, |k| NATIVE_KEYS.contains(&k));
            b.version = if web.is_some() { 1 } else { 2 };
            b.settings = Some(SettingsPart {
                values: settings_of(&all, is_preference),
                web,
                native: (!native.is_empty()).then_some(native),
            });
        }
        if want("playlists") {
            b.playlists = Some(playlists(conn)?);
        }
        if want("history") {
            b.history = Some(history(conn)?);
        }
        if want("connections") {
            b.connections = Some(settings_of(&all, |k| CONNECTION_KEYS.contains(&k)));
        }
        if want("friends") {
            let row = all.iter().find(|(k, _)| k == crate::friends::SETTING);
            b.friends = row.map(|(_, v)| v.clone());
        }
        if want("credentials") {
            b.credentials = Some(CredentialsPart {
                values: settings_of(&all, |k| CREDENTIAL_KEYS.contains(&k)),
                accounts: accounts(conn)?,
            });
        }
        Ok(b)
    })
    .map_err(|e| e.to_string())
}

/// Publish a complete file in one operation. An interruption before publication can leave a
/// partial file, but cannot truncate an existing backup or expose partial JSON at the final path.
pub fn write_file(path: &Path, backup: &Backup, replace: bool) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = tempfile::Builder::new()
        .prefix(".limusic-backup-")
        .suffix(".partial")
        .tempfile_in(parent)
        .map_err(|e| e.to_string())?;
    {
        let mut writer = BufWriter::new(temp.as_file_mut());
        serde_json::to_writer_pretty(&mut writer, backup).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
    }
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    if replace {
        temp.persist(path).map_err(|e| e.error.to_string())?;
    } else {
        temp.persist_noclobber(path).map_err(|e| e.error.to_string())?;
    }
    #[cfg(unix)]
    std::fs::File::open(parent).and_then(|dir| dir.sync_all()).map_err(|e| e.to_string())?;
    Ok(())
}

/// Every section, for the dialog's counts when it opens the export picker.
pub fn manifest(db: &Db, web: Option<BTreeMap<String, String>>) -> Result<Manifest, String> {
    let b = export(db, &KINDS.map(str::to_owned), web)?;
    Ok(Manifest {
        app_version: b.app_version.clone(),
        exported_at: b.exported_at,
        version: b.version,
        present: b.present(),
        counts: b.counts(),
    })
}

/// The file behind `text`, or the code the UI words (`bad_format`, `too_new`, `unreadable`).
pub fn parse(text: &str) -> Result<Backup, String> {
    let b: Backup = serde_json::from_str(text).map_err(|_| "unreadable".to_owned())?;
    if b.format != FORMAT {
        return Err("bad_format".into());
    }
    if b.version > VERSION {
        return Err("too_new".into());
    }
    Ok(b)
}

pub fn read_manifest(text: &str) -> Result<Manifest, String> {
    let b = parse(text)?;
    Ok(Manifest {
        app_version: b.app_version.clone(),
        exported_at: b.exported_at,
        version: b.version,
        present: b.present(),
        counts: b.counts(),
    })
}

/// Put the sections `kinds` names back, all of them or none. `Err("missing:<kind>")` when the file
/// holds nothing for one the caller asked for: the dialog never offers it, a hand-edited file can.
pub fn restore(db: &Db, b: &Backup, kinds: &[String]) -> Result<Restored, String> {
    let want = |k: &str| kinds.iter().any(|x| x == k);
    for kind in KINDS {
        if !want(kind) {
            continue;
        }
        if !b.present().contains(&kind) {
            return Err(format!("missing:{kind}"));
        }
    }
    db.in_transaction(|conn| {
        if let Some(s) = b.settings.as_ref().filter(|_| want("settings")) {
            // Every preference this release knows, so a key the file doesn't have goes back to its
            // default rather than keeping whatever this install had. Only preferences are written
            // back: a hand-edited file cannot smuggle a credential or a cache in through this.
            for key in preference_keys() {
                conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
            }
            write_settings(conn, &only(&s.values, is_preference))?;
            if s.web.is_some() {
                // Until the webview applies the restore, its previous snapshot is obsolete.
                conn.execute("DELETE FROM settings WHERE key = ?1", [AUTO_WEB_PREFS_KEY])?;
            }
            if let Some(native) = &s.native {
                for key in NATIVE_KEYS {
                    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
                }
                write_settings(conn, &only(native, |k| NATIVE_KEYS.contains(&k)))?;
            }
        }
        if let Some(c) = b.connections.as_ref().filter(|_| want("connections")) {
            for key in CONNECTION_KEYS {
                conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
            }
            write_settings(conn, &only(c, |k| CONNECTION_KEYS.contains(&k)))?;
        }
        if let Some(row) = b.friends.as_ref().filter(|_| want("friends")) {
            let here: Option<String> = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    [crate::friends::SETTING],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(row) = crate::friends::restored(row, here.as_deref()) {
                // Another profile's list goes with it.
                for key in crate::friends::KEYS {
                    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
                }
                write_settings(conn, &[(crate::friends::SETTING.to_owned(), row)].into())?;
            }
        }
        if let Some(cr) = b.credentials.as_ref().filter(|_| want("credentials")) {
            for key in CREDENTIAL_KEYS {
                conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
            }
            write_settings(conn, &only(&cr.values, |k| CREDENTIAL_KEYS.contains(&k)))?;
            conn.execute("DELETE FROM accounts", [])?;
            for a in &cr.accounts {
                conn.execute(
                    "INSERT INTO accounts(id, session_cookie, data_sync_id, selected_identity_json, \
                     account_json, visitor_data, added_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        a.id,
                        a.session_cookie,
                        a.data_sync_id,
                        a.selected_identity_json,
                        a.account_json,
                        a.visitor_data,
                        a.added_at
                    ],
                )?;
            }
        }
        if let Some(p) = b.playlists.as_ref().filter(|_| want("playlists")) {
            conn.execute("DELETE FROM local_playlist_tracks", [])?;
            conn.execute("DELETE FROM local_playlists", [])?;
            for pl in &p.playlists {
                conn.execute(
                    "INSERT INTO local_playlists(id, title, description, created_at, updated_at) \
                     VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![pl.id, pl.title, pl.description, pl.created_at, pl.updated_at],
                )?;
            }
            for t in &p.tracks {
                conn.execute(
                    "INSERT INTO local_playlist_tracks(id, playlist_id, video_id, song_json, \
                     added_at, pos) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                    params![t.id, t.playlist_id, t.video_id, t.song_json, t.added_at, t.pos],
                )?;
            }
        }
        if let Some(h) = b.history.as_ref().filter(|_| want("history")) {
            conn.execute("DELETE FROM listens", [])?;
            conn.execute("DELETE FROM listen_songs", [])?;
            for l in &h.listens {
                // A file from before `listens_play` or `listens_received` can hold the same play
                // twice: keep the longest.
                conn.execute(
                    "INSERT INTO listens(id, video_id, played_at, secs, origin)
                     VALUES(?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT DO UPDATE SET secs = max(secs, excluded.secs)",
                    params![l.id, l.video_id, l.played_at, l.secs, l.origin],
                )?;
            }
            for s in &h.songs {
                conn.execute(
                    "INSERT INTO listen_songs(video_id, song_json) VALUES(?1, ?2)",
                    params![s.video_id, s.song_json],
                )?;
            }
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok(Restored {
        web: b.settings.as_ref().filter(|_| want("settings")).and_then(|s| s.web.clone()),
        counts: b.counts(),
    })
}

fn settings_of(all: &[(String, String)], keep: impl Fn(&str) -> bool) -> BTreeMap<String, String> {
    all.iter().filter(|(k, _)| keep(k)).cloned().collect()
}

/// The rows of `values` that belong to the section being restored. A valid file can still carry a
/// key under the wrong section, and Connections must never land a cookie past the Credentials
/// warning.
fn only(
    values: &BTreeMap<String, String>,
    keep: impl Fn(&str) -> bool,
) -> BTreeMap<String, String> {
    values.iter().filter(|(k, _)| keep(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn write_settings(conn: &Connection, values: &BTreeMap<String, String>) -> rusqlite::Result<()> {
    for (key, value) in values {
        conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
    }
    Ok(())
}

fn playlists(conn: &Connection) -> rusqlite::Result<PlaylistsPart> {
    let mut stmt = conn.prepare(
        "SELECT id, title, description, created_at, updated_at FROM local_playlists ORDER BY id",
    )?;
    let list = stmt
        .query_map([], |r| {
            Ok(PlaylistRow {
                id: r.get(0)?,
                title: r.get(1)?,
                description: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut stmt = conn.prepare(
        "SELECT id, playlist_id, video_id, song_json, added_at, pos \
         FROM local_playlist_tracks ORDER BY id",
    )?;
    let tracks = stmt
        .query_map([], |r| {
            Ok(PlaylistTrackRow {
                id: r.get(0)?,
                playlist_id: r.get(1)?,
                video_id: r.get(2)?,
                song_json: r.get(3)?,
                added_at: r.get(4)?,
                pos: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(PlaylistsPart { playlists: list, tracks })
}

fn history(conn: &Connection) -> rusqlite::Result<HistoryPart> {
    let mut stmt =
        conn.prepare("SELECT id, video_id, played_at, secs, origin FROM listens ORDER BY id")?;
    let listens = stmt
        .query_map([], |r| {
            Ok(ListenRow {
                id: r.get(0)?,
                video_id: r.get(1)?,
                played_at: r.get(2)?,
                secs: r.get(3)?,
                origin: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut stmt =
        conn.prepare("SELECT video_id, song_json FROM listen_songs ORDER BY video_id")?;
    let songs = stmt
        .query_map([], |r| Ok(SongRow { video_id: r.get(0)?, song_json: r.get(1)? }))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(HistoryPart { listens, songs })
}

fn accounts(conn: &Connection) -> rusqlite::Result<Vec<AccountRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_cookie, data_sync_id, selected_identity_json, account_json, \
         visitor_data, added_at FROM accounts ORDER BY added_at",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(AccountRow {
            id: r.get(0)?,
            session_cookie: r.get(1)?,
            data_sync_id: r.get(2)?,
            selected_identity_json: r.get(3)?,
            account_json: r.get(4)?,
            visitor_data: r.get(5)?,
            added_at: r.get(6)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A friends key in a "settings only" copy would hand the profile to whoever gets the file, and
    /// who someone's friends are belongs in none.
    #[test]
    fn friends_travel_in_their_own_section_or_not_at_all() {
        let there = db();
        there.set_setting(crate::friends::SETTING, r#"{"key":"theirs"}"#);
        there.set_setting(crate::friends::CACHE, "Leo");
        let text = |kinds: &[String]| {
            serde_json::to_string(&export(&there, kinds, Some(BTreeMap::new())).unwrap()).unwrap()
        };
        assert!(text(&["friends".to_owned()]).contains("theirs"));
        let rest: Vec<_> = kinds().into_iter().filter(|k| k != "friends").collect();
        assert!(!text(&rest).contains("theirs"));
        assert!(!text(&kinds()).contains("Leo"));
    }

    #[test]
    fn a_restore_never_mixes_two_friends_profiles_or_loses_the_only_key() {
        let there = db();
        let without = export(&there, &kinds(), None).unwrap();
        assert!(!without.present().contains(&"friends"), "no profile, no section");
        there.set_setting(crate::friends::SETTING, r#"{"key":"theirs"}"#);
        let with = export(&there, &kinds(), None).unwrap();
        let here = db();
        let ours = r#"{"key":"ours"}"#;
        for key in crate::friends::KEYS {
            here.set_setting(key, ours);
        }
        restore(&here, &without, &["credentials".to_owned()]).unwrap();
        restore(&here, &with, &["credentials".to_owned()]).unwrap();
        let mut broken = export(&there, &["friends".to_owned()], None).unwrap();
        broken.friends = Some("theirs".into());
        restore(&here, &broken, &["friends".to_owned()]).unwrap();
        assert!(crate::friends::KEYS.iter().all(|k| here.get_setting(k).as_deref() == Some(ours)));
        restore(&here, &with, &["friends".to_owned()]).unwrap();
        let now = crate::friends::KEYS.map(|k| here.get_setting(k));
        assert_eq!(now, [Some(r#"{"key":"theirs"}"#.into()), None, None]);
    }

    #[test]
    fn backup_publication_preserves_previous_files_and_leaves_valid_json() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("backup.json");
        let interrupted = folder.path().join(".limusic-backup-interrupted.partial");
        std::fs::write(&interrupted, br#"{"format":"limusic-backup","#).unwrap();

        let mut backup = Backup { format: FORMAT.into(), version: VERSION, ..Backup::default() };
        write_file(&path, &backup, false).unwrap();

        backup.exported_at = 17;
        assert!(write_file(&path, &backup, false).is_err());
        let original = std::fs::read_to_string(&path).unwrap();
        assert_eq!(parse(&original).unwrap().exported_at, 0);

        write_file(&path, &backup, true).unwrap();
        let replacement = std::fs::read_to_string(&path).unwrap();
        assert_eq!(parse(&replacement).unwrap().exported_at, 17);
        assert!(parse(&std::fs::read_to_string(interrupted).unwrap()).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    fn db() -> Db {
        Db::open(std::path::Path::new(":memory:")).unwrap()
    }

    fn kinds() -> Vec<String> {
        KINDS.map(str::to_owned).to_vec()
    }

    /// One of everything a backup is for: a preference, a connection, a credential, a play, a
    /// playlist, the song a play was filed as, and a lyric picked by hand.
    fn seed(db: &Db) {
        db.set_setting("volume", "42");
        db.set_setting("lastfm_username", "someone");
        db.set_setting("session_cookie", "SID=secret");
        db.set_setting("lastfm_session_key", "lastfm-secret");
        db.set_setting(crate::friends::SETTING, r#"{"key":"friends-secret"}"#);
        db.set_setting("proxy", "http://me:hunter2@proxy.local:8080");
        db.set_setting("potoken_session", "{\"token\":\"attested\"}");
        db.in_transaction(|c| {
            c.execute("INSERT INTO listens(id, video_id, played_at, secs) VALUES(1, 'v1', 100, 30)", [])?;
            c.execute("INSERT INTO listen_songs(video_id, song_json) VALUES('v1', '{\"title\":\"One\"}')", [])?;
            c.execute("INSERT INTO local_playlists(id, title, description, created_at, updated_at) VALUES(7, 'Mix', '', 1, 2)", [])?;
            c.execute("INSERT INTO local_playlist_tracks(playlist_id, video_id, song_json, added_at) VALUES(7, 'v1', '{}', 3)", [])?;
            c.execute("INSERT INTO lyrics_cache(video_id, lyrics, fetched_at) VALUES('v1', '{\"pinned\":true}', 5)", [])?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_full_file_round_trips() {
        let source = db();
        seed(&source);
        let text =
            serde_json::to_string(&export(&source, &kinds(), Some(BTreeMap::new())).unwrap())
                .unwrap();

        let target = db();
        let kept = |c: &Connection, lyric: &str| {
            c.execute(
                "INSERT INTO lyrics_cache(video_id, lyrics, fetched_at) VALUES('local', ?1, 1)",
                [lyric],
            )
        };
        target
            .with_conn(|c| {
                kept(c, "{\"pinned\":true}")?;
                Ok(())
            })
            .unwrap();
        let restored = restore(&target, &parse(&text).unwrap(), &kinds()).unwrap();

        assert_eq!(target.get_setting("volume").as_deref(), Some("42"));
        assert_eq!(target.get_setting("lastfm_username").as_deref(), Some("someone"));
        assert_eq!(target.get_setting("session_cookie").as_deref(), Some("SID=secret"));
        assert_eq!(restored.counts.plays, 1);
        assert_eq!(restored.counts.playlists, 1);
        assert!(!text.contains("pinned"), "lyrics are not in the file");
        assert!(
            target
                .with_conn(|c| Ok(c.query_row(
                    "SELECT lyrics FROM lyrics_cache WHERE video_id = 'local'",
                    [],
                    |r| r.get::<_, String>(0)
                )?))
                .is_ok(),
            "a restore leaves this install's lyrics alone"
        );
        let again =
            serde_json::to_string(&export(&target, &kinds(), Some(BTreeMap::new())).unwrap())
                .unwrap();
        let a = serde_json::from_str::<serde_json::Value>(&text).unwrap();
        let b = serde_json::from_str::<serde_json::Value>(&again).unwrap();
        assert_eq!(a["history"], b["history"], "the same play comes back");
        assert_eq!(a["playlists"], b["playlists"], "the same playlist comes back");
        assert!(a["friends"].is_string() && a["friends"] == b["friends"], "and the same profile");
        assert_eq!(a["settings"], b["settings"], "the same settings come back");
    }

    #[test]
    fn a_copy_without_credentials_holds_no_secret() {
        let source = db();
        seed(&source);
        let kinds = vec!["settings".to_owned(), "playlists".to_owned(), "history".to_owned()];
        let text = serde_json::to_string(&export(&source, &kinds, Some(BTreeMap::new())).unwrap())
            .unwrap();
        assert!(!text.contains("SID=secret"), "the session cookie stays behind");
        assert!(!text.contains("lastfm_session_key"));
        assert!(!text.contains("friends-secret"));
        assert!(!text.contains("potoken_session"), "an expiring attestation is not a setting");
        assert!(
            !text.contains("hunter2"),
            "a proxy address can hold a password, so it stays behind"
        );
        assert!(text.contains("42"), "an ordinary preference goes along");
    }

    #[test]
    fn the_device_link_stays_on_its_computer() {
        let source = db();
        seed(&source);
        source.set_setting("device_link", r#"{"device_id":"theirs"}"#);
        let text =
            serde_json::to_string(&export(&source, &kinds(), Some(BTreeMap::new())).unwrap())
                .unwrap();
        assert!(!text.contains("theirs"), "the link stays behind");

        let target = db();
        target.set_setting("device_link", r#"{"device_id":"mine"}"#);
        let mut b = parse(&text).unwrap();
        // A file from an older release still carries one.
        let old = b.credentials.as_mut().unwrap();
        old.values.insert("device_link".into(), r#"{"device_id":"theirs"}"#.into());
        restore(&target, &b, &kinds()).unwrap();
        assert_eq!(target.get_setting("device_link").as_deref(), Some(r#"{"device_id":"mine"}"#));
    }

    #[test]
    fn one_section_restores_alone() {
        let source = db();
        seed(&source);
        let text =
            serde_json::to_string(&export(&source, &kinds(), Some(BTreeMap::new())).unwrap())
                .unwrap();
        let target = db();
        target.set_setting("volume", "7");
        let restored = restore(&target, &parse(&text).unwrap(), &["playlists".to_owned()]).unwrap();
        assert_eq!(target.get_setting("volume").as_deref(), Some("7"), "settings were left alone");
        assert!(restored.web.is_none(), "and the UI is handed no preferences to write");
        assert_eq!(target.with_conn(playlists).unwrap().playlists.len(), 1);
    }

    /// The bug that made the first version of this sign people out of everything: the section the
    /// dialog ticks by default deleted the rows it is not supposed to touch.
    #[test]
    fn a_settings_restore_leaves_every_other_row_alone() {
        let source = db();
        seed(&source);
        source.set_setting("crossfade", "1");
        let text = serde_json::to_string(
            &export(&source, &["settings".to_owned()], Some(BTreeMap::new())).unwrap(),
        )
        .unwrap();

        let target = db();
        target.set_setting("volume", "7");
        target.set_setting("crossfade_secs", "9");
        target.set_setting("session_cookie", "SID=mine");
        target.set_setting("lastfm_session_key", "key-mine");
        target.set_setting("proxy", "http://other.local:9999");
        target.set_setting("queue_json", "[1]");

        let restored = restore(&target, &parse(&text).unwrap(), &["settings".to_owned()]).unwrap();
        assert!(restored.web.is_some(), "the UI is handed the file's preferences to write");
        assert_eq!(target.get_setting("volume").as_deref(), Some("42"), "the file's value lands");
        assert_eq!(target.get_setting("crossfade").as_deref(), Some("1"));
        assert_eq!(target.get_setting("crossfade_secs"), None, "one the file lacks is a default");
        for key in ["session_cookie", "lastfm_session_key", "proxy", "queue_json"] {
            assert!(target.get_setting(key).is_some(), "{key} belongs to no settings section");
        }
        assert_eq!(target.get_setting("session_cookie").as_deref(), Some("SID=mine"));
        assert_eq!(target.get_setting("queue_json").as_deref(), Some("[1]"));
    }

    #[test]
    fn a_hand_edited_section_cannot_write_another_sections_rows() {
        let mut b = export(&db(), &kinds(), Some(BTreeMap::new())).unwrap();
        let s = b.settings.as_mut().unwrap();
        s.values.insert("session_cookie".into(), "SID=smuggled".into());
        s.values.insert("queue_json".into(), "[1]".into());
        b.connections.as_mut().unwrap().insert("session_cookie".into(), "SID=smuggled".into());
        b.credentials.as_mut().unwrap().values.insert("queue_json".into(), "[1]".into());
        let target = db();
        restore(&target, &b, &["settings".to_owned(), "connections".to_owned()]).unwrap();
        assert_eq!(target.get_setting("session_cookie"), None, "no cookie past the warning");
        restore(&target, &b, &["credentials".to_owned()]).unwrap();
        assert_eq!(target.get_setting("queue_json"), None);
    }

    /// Settings is an allow list: only what the app offers as a preference, never a credential, a
    /// service name, a cache or a marker.
    #[test]
    fn only_preferences_belong_to_the_settings_section() {
        assert!(is_preference("volume"));
        assert!(is_preference("global_hotkeys"));
        assert!(is_preference("lt_auto_admit"));
        for key in INTERNAL_KEYS {
            assert!(!is_preference(key), "{key} is a cache or a marker");
        }
        for key in CREDENTIAL_KEYS {
            assert!(!is_preference(key), "{key} is a way into an account");
        }
        for key in CONNECTION_KEYS {
            assert!(!is_preference(key), "{key} names a signed-in service");
        }
        for key in LOCAL_ONLY_KEYS {
            assert!(!is_preference(key), "{key} stays on this machine");
        }
        assert!(!is_preference("some_key_a_later_release_adds"));
    }

    #[test]
    fn a_section_the_file_lacks_is_refused() {
        let source = db();
        seed(&source);
        let text = serde_json::to_string(
            &export(&source, &["playlists".to_owned()], Some(BTreeMap::new())).unwrap(),
        )
        .unwrap();
        let err = restore(&db(), &parse(&text).unwrap(), &kinds()).map(|_| ()).unwrap_err();
        assert!(err.starts_with("missing:"), "{err}");
    }

    #[test]
    fn a_file_from_a_later_release_is_refused() {
        let mut b = export(&db(), &kinds(), Some(BTreeMap::new())).unwrap();
        b.version = VERSION + 1;
        assert_eq!(parse(&serde_json::to_string(&b).unwrap()).map(|_| ()).unwrap_err(), "too_new");
        assert_eq!(parse("{}").map(|_| ()).unwrap_err(), "bad_format");
        assert_eq!(parse("not json").map(|_| ()).unwrap_err(), "unreadable");
    }

    #[test]
    fn the_native_apps_preferences_ride_with_settings_and_its_caches_stay_behind() {
        let source = db();
        source.set_setting("native_theme", "rose");
        source.set_setting("native_recent_searches", "[\"private\"]");
        let b = export(&source, &["settings".to_owned()], None).unwrap();
        let s = b.settings.as_ref().unwrap();
        assert_eq!(s.web, None, "no webview copy, no web map");
        assert_eq!(
            s.native.as_ref().unwrap().get("native_theme").map(String::as_str),
            Some("rose")
        );
        assert!(!s.values.contains_key("native_theme"), "the native map carries it, once");
        let text = serde_json::to_string(&b).unwrap();
        assert!(!text.contains("private"), "recent searches are not a preference");

        let target = db();
        target.set_setting("native_radius", "4");
        target.set_setting("native_recent_searches", "[\"mine\"]");
        restore(&target, &parse(&text).unwrap(), &["settings".to_owned()]).unwrap();
        assert_eq!(target.get_setting("native_theme").as_deref(), Some("rose"));
        assert_eq!(target.get_setting("native_radius"), None, "one the file lacks is a default");
        assert_eq!(target.get_setting("native_recent_searches").as_deref(), Some("[\"mine\"]"));
    }

    /// A file made where the native app never ran (or before it was carried) says nothing about its
    /// preferences, and one made where there was no webview says nothing about the webview's.
    #[test]
    fn a_file_without_a_front_ends_map_leaves_that_front_end_alone() {
        let source = db();
        source.set_setting("volume", "42");
        let text = serde_json::to_string(&export(&source, &["settings".to_owned()], None).unwrap())
            .unwrap();
        assert!(!text.contains("\"web\""), "{text}");
        assert!(text.contains("\"version\":2"), "a build that cannot omit it refuses the file");
        let with_web = export(&source, &["settings".to_owned()], Some(BTreeMap::new())).unwrap();
        assert_eq!(with_web.version, 1, "older builds still read every file they can");
        assert!(!text.contains("\"native\""), "{text}");

        let target = db();
        target.set_setting("native_theme", "rose");
        target.set_setting(AUTO_WEB_PREFS_KEY, "{}");
        let restored = restore(&target, &parse(&text).unwrap(), &["settings".to_owned()]).unwrap();
        assert_eq!(target.get_setting("volume").as_deref(), Some("42"));
        assert_eq!(target.get_setting("native_theme").as_deref(), Some("rose"));
        assert!(restored.web.is_none(), "the webview is handed nothing to write");
        assert!(target.get_setting(AUTO_WEB_PREFS_KEY).is_some(), "its snapshot still holds");
    }

    #[test]
    fn native_keys_are_neither_shared_preferences_nor_internal() {
        for key in NATIVE_KEYS {
            assert!(!is_preference(key), "{key}");
            assert!(!NATIVE_INTERNAL_KEYS.contains(&key), "{key}");
        }
    }
}
