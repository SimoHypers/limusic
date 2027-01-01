//! App state: transport, player, db, and the queue/playback manager. context/11.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use std::sync::Arc;

use innertube::{
    AccountIdentity, AccountInfo, AudioQuality, BlockList, Clients, InnerTube, SongItem,
    MAIN_CLIENT,
};
use karaoke::cache::PinSlot;
use listen_protocol::{Playback, PlaybackKind, RemoteAction, Track};
use player::Player;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::db::{now_secs, Db, StoredAccount};
use crate::devicelink::{LinkCommand, LinkSession, Publish, RemoteView};
use crate::discord::DiscordHandle;
use crate::equalizer::Equalizer;
use crate::friends::FriendsSession;
use crate::host::App;
use crate::listentogether::follow::{Act, Follow, Move, JUMP};
use crate::listentogether::{LtSession, SyncCommand};
use crate::media::MediaHandle;
use crate::orchestrator::{Orchestrator, PlaybackData, PlaybackPing, ResolveError};
use crate::watchtime::{Target, Watch};

/// Synthetic browseId for the On Repeat playlist. Not a YouTube id: `get_playlist` intercepts it
/// and builds the page from local play counts, so it must never collide with a real browseId
/// (`VL…` / `MPRE…` / `RD…`).
pub const ON_REPEAT_ID: &str = "LIMUSIC_ON_REPEAT";
/// How far back On Repeat looks. A month is long enough to survive a quiet week and short enough
/// that the list still turns over with what you're actually playing.
pub const ON_REPEAT_WINDOW_SECS: i64 = 30 * 24 * 60 * 60;
/// How many songs it holds.
pub const ON_REPEAT_LIMIT: usize = 20;

/// A playlist kept on this machine (issue #251) is the browseId `LOCALPLAYLIST:<row id>`. Like On
/// Repeat, the playlist commands intercept it and answer from SQLite, and YouTube never sees one.
pub const LOCAL_PLAYLIST_PREFIX: &str = "LOCALPLAYLIST:";

pub fn is_local_playlist(id: &str) -> bool {
    id.starts_with(LOCAL_PLAYLIST_PREFIX)
}

/// When the index was last crawled, as unix seconds. `_v2`: the key changed when Liked Music joined
/// the index, so an install with a fresh stamp re-crawled once instead of showing hearts empty for
/// another six hours.
pub const PLAYLIST_INDEX_STAMP: &str = "playlist_index_synced_at_v2";
/// The library playlists the last crawl found this account can't edit (saved from someone else),
/// as a JSON array of ids. The add-to-playlist picker leaves them out (#651).
pub const PLAYLIST_INDEX_READONLY: &str = "playlist_index_readonly";

/// Raised by the front-end once its UI has mounted (the Tauri app's `show_main`), whether it shows the window or stays in the
/// tray. `play_on_start` waits for it: started off the setup timeline, the music began while the
/// window was still coming up.
pub static UI_MOUNTED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The level mute-toggle returns to. The UI's `set_volume` writes it too, so muting in the app and
/// unmuting with the hotkey (or the reverse) lands on the same level.
pub static LAST_NONZERO_VOLUME: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(100);

/// One play as it is being heard. See `AppState::hear`.
#[derive(Default)]
struct Listen {
    /// Its `listens` row, from the moment it counts as a play (the latch in `on_position`).
    row: Option<i64>,
    /// Seconds actually heard, and how many of them the row has.
    heard: f64,
    saved: f64,
    /// The previous position tick, which the next one is measured against.
    last_pos: Option<f64>,
}

/// How long the sleep timer takes to bring the music down before it pauses it, in milliseconds.
const SLEEP_FADE_MS: u64 = 10_000;

/// The sound's amplitude `left` milliseconds before the sleep timer pauses it: squared, so the ear
/// hears it leave evenly instead of all at the end.
fn sleep_gain(left: u64) -> f64 {
    (left as f64 / SLEEP_FADE_MS as f64).min(1.).powi(2)
}

/// When the sleep timer pauses playback.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SleepTimer {
    /// At this Unix time, in milliseconds.
    At(u64),
    /// When the playing track ends, instead of moving on to the next.
    EndOfTrack,
}

/// How long other media must play before the music pauses, and how long it must stay quiet before
/// the music resumes. The gap absorbs the status blip when another player switches tracks: YouTube
/// waits 8 s before autoplaying the next video and reads "not playing" for all of it, so the resume
/// delay has to outlast that, plus up to a second each way for the watcher's polling.
const AUTO_PAUSE_DELAY: Duration = Duration::from_secs(1);
const AUTO_RESUME_DELAY: Duration = Duration::from_secs(10);

/// What [`AppState::hold_tempo`] was last asked for, and the listener's own tempo while the lyric
/// editor's is on.
#[derive(Default)]
struct HeldTempo {
    wanted: Option<f64>,
    own: Option<f64>,
}

pub struct AppState {
    pub it: InnerTube,
    pub clients: Clients,
    pub player: Player,
    pub db: Arc<Db>,
    pub app: App,
    pub orchestrator: Arc<Orchestrator>,
    /// Listen Together session (context/19). Drives host broadcasts + guest gating.
    pub lt: Arc<LtSession>,
    // Serialize effect commands with the room's tempo reset, including requests already pending.
    playback_effects: Mutex<()>,
    /// The lyric editor's tempo, and the listener's own while it is on ([`Self::hold_tempo`]).
    held_tempo: std::sync::Mutex<HeldTempo>,
    /// The equalizer as the listener left it ([`Self::set_equalizer`]).
    equalizer: std::sync::Mutex<Equalizer>,
    /// The song is let through as it is, to compare ([`Self::hear_original`]).
    equalizer_original: AtomicBool,
    /// One change to the player's equalizer at a time, each reading the latest inside its turn.
    equalizer_apply: std::sync::Mutex<()>,
    /// How much of the vocals karaoke leaves in, in percent ([`Self::set_karaoke_vocals`]).
    karaoke_vocals: std::sync::atomic::AtomicU8,
    /// Held while the player is brought to it, so that the latest level is the last one set.
    karaoke_vocals_apply: std::sync::Mutex<()>,
    /// Crossfade held off for this session: the lyric editor (while open) or /review (while its
    /// song plays) needs the song's last seconds, and a fade swaps to the next one before them
    /// (#694). Read by [`Self::apply_crossfade`], and by `hear` so editing time stays out of the
    /// stats. The setting itself is never written.
    crossfade_hold: AtomicBool,
    /// One [`Self::apply_crossfade`] at a time. Each reads its inputs (the hold, the room, the
    /// setting) inside its turn, so the last one to write is also the last one to read.
    crossfade_apply: Mutex<()>,
    /// Device link: the phone as a remote, and Continue here (`crate::devicelink`).
    pub link: Arc<LinkSession>,
    /// Friends: what they play and what they send (`crate::friends`).
    pub friends: Arc<FriendsSession>,
    /// mpv's on-disk audio cache dir (context/14) — wiped by the settings "Clear caches" action.
    pub cache_dir: std::path::PathBuf,
    /// The app data dir, where the SQLite file lives.
    data_dir: std::path::PathBuf,
    /// OS media integration (MPRIS/SMTC/NowPlaying). `None` if it failed to init. context/16.
    media: Option<MediaHandle>,
    /// Discord rich presence. Fed the same track/playback changes as `media`; gated on the
    /// `discord_rpc` setting inside its own thread.
    discord: Option<DiscordHandle>,
    /// Last.fm + ListenBrainz scrobbler. Same feed again; each half parks until its own
    /// credential is set (session key via the titlebar button, user token via Scrobbling settings).
    pub lastfm: crate::lastfm::LastfmHandle,
    queue: Mutex<QueueState>,
    /// Bumped on every explicit `play`/jump so superseded async resolves discard their result
    /// (cancellation without JoinHandle bookkeeping). context/06 §6.
    generation: AtomicU64,
    /// Bumped by the `rate` command. [`Self::refresh_from_next`] samples it before its round trip
    /// and throws the answer away if it moved: a like landing in that ~400 ms window is newer
    /// than what YouTube was asked, and applying the stale reply would flip the heart back.
    pub rate_epoch: AtomicU64,
    /// The comments panel's tokens and commands. Cleared by `get_comments` and on every auth
    /// change ([`Self::clear_comments`]). Never held across an `.await`.
    pub comments: std::sync::Mutex<innertube::CommentsSession>,
    /// A one-shot resume position `(videoId, secs)` set by `restore_queue` and consumed by the
    /// next `start_current` — applied only when that track is the one being started, so jumping to
    /// a different track first doesn't inherit the old position (context/11).
    pending_seek: std::sync::Mutex<Option<(String, f64)>>,
    /// Whether the watch-history ping has already fired for the current play (latched, so the
    /// frequent position events fire it exactly once; cleared wherever a fresh play starts).
    /// An atomic rather than a `QueueState` field because `on_position` runs on every raw mpv
    /// tick, well above the 4 Hz the UI emit is throttled to, and the flag is latched true for all
    /// but the first ~30 seconds of each track: taking the app's most contended lock to read it
    /// stalled the event pump behind `emit_queue`, `persist_queue`, `prime_lookahead` and the
    /// Listen Together broadcasts for nothing.
    history_pinged: AtomicBool,
    /// The play being heard right now, for the listening stats (#396). See [`Self::hear`].
    listen: std::sync::Mutex<Listen>,
    /// The current play's watch time (#764). See [`crate::watchtime`].
    watch: std::sync::Mutex<Watch>,
    /// The parts of a music video that are not music. See [`Self::skip_offtopic`].
    pub(crate) offtopic: std::sync::Mutex<crate::offtopic::Skips>,
    /// Mirror of mpv's pause flag (set in `media_set_playing`). Position ticks must consult this
    /// instead of assuming "playing" — mpv fires `time-pos` on seeks while paused too.
    is_playing: AtomicBool,
    /// The `auto_pause_other_audio` setting, mirrored so the watcher callback needn't read the db.
    auto_pause_enabled: AtomicBool,
    /// The watcher's last report: is another app playing media right now.
    external_audio: AtomicBool,
    /// True only while we hold the music paused because of other media, so we resume our own
    /// pause and never one the user made.
    auto_paused: AtomicBool,
    /// Bumped on every state change and settings change; a delayed action runs only if it is
    /// still the latest.
    auto_pause_gen: AtomicU64,
    /// The `generation` the sleep timer last paused in: a start still on its way then stays paused.
    slept: AtomicU64,
    /// The sleep timer, if one is set ([`Self::set_sleep_timer`]).
    sleep_timer: std::sync::Mutex<Option<SleepTimer>>,
    /// The UI shows another linked device's playback (`link_remote_refresh`): its track, position
    /// and queue reach the windows instead of ours, and the playback methods control it.
    remote_on: AtomicBool,
    /// Bumped when `remote_on` turns on, so only the latest position ticker runs.
    remote_gen: AtomicU64,
    /// What the windows were last sent of the other device (track id, queue), so a position
    /// report doesn't resend the queue.
    remote_sent: std::sync::Mutex<(String, String)>,
    /// A seek sent to the other device: its old position isn't ticked over the new one until then.
    remote_hold: std::sync::Mutex<Option<std::time::Instant>>,
    /// A file opened and its sound hasn't started yet. Its track was published to the linked
    /// devices before that, so they are checked against the first moving position (`on_position`).
    link_unheard: AtomicBool,
    /// Listen Together guest: how this player keeps to the room.
    lt_follow: std::sync::Mutex<Follow>,
    /// The room's song this player has open, `None` while another one loads.
    lt_loaded: std::sync::Mutex<Option<String>>,
    /// [`Self::lt_keep_step`] runs.
    lt_stepping: AtomicBool,
    /// Latest mpv position (f64 bits) + wall-clock secs of the last DB write, for throttled
    /// resume-position persistence.
    latest_position: AtomicU64,
    last_pos_persist: AtomicU64,
    /// Wall-clock secs of the last position tick handed to Discord and Last.fm (throttled ~1s).
    last_media_push: AtomicU64,
    /// What the OS media controls were last told, so a tick they can work out themselves is
    /// dropped ([`MediaPush::due`]).
    last_media_state: std::sync::Mutex<Option<MediaPush>>,
    /// videoId → (the googlevideo URL the loopback proxy streams from, unix seconds it stops being
    /// treated as usable). Written by the `video_stream` command, read by `videoproxy::handle` and
    /// by `video_stream` itself: an entry that is still live answers a reopen with no network at
    /// all, where re-resolving costs up to two `/player` round trips the user waits through.
    /// ponytail: cleared wholesale at 8 entries rather than LRU-evicted. The player view only ever
    /// looks at one track at a time, so a real LRU would be book-keeping for nothing.
    video_urls: std::sync::Mutex<std::collections::HashMap<String, (String, i64)>>,
    /// Fingerprint of the item list the UI was last sent (see `queue_fingerprint`). When it is
    /// unchanged, `emit_queue` sends the small `queue-index` event instead of megabytes of JSON:
    /// a Tauri event inlines its payload into a JavaScript source string, so a 5,000-track queue
    /// costs ~26 ms of parse in the webview every time it crosses.
    last_queue_fingerprint: AtomicU64,
    /// Dirty key (`persist_fingerprint`) last written to `queue_json`. Same trick as
    /// `last_queue_fingerprint`, for the persistence side: an advance rewrites 40 bytes rather
    /// than the whole blob.
    last_persisted_fingerprint: AtomicU64,
    /// One authentication transition at a time: [`Self::sign_in`], [`Self::switch_account`],
    /// [`Self::sign_out`]. Each reads the cookie and identity, awaits YouTube, then writes both to
    /// the transport and the database, so two of them overlapping lets the loser land last and
    /// win: a failed heal restoring its stale snapshot over a fresh login, or a heal completing
    /// after the user signed out and putting them back in. Async because it is held across those
    /// awaits, which a std `Mutex` cannot be.
    auth: tokio::sync::Mutex<()>,
    /// Serializes concurrent source reloads and lookahead priming.
    reload_mutex: tokio::sync::Mutex<()>,
    /// Set once at startup, after this state exists (the engine is built from it).
    pub karaoke: std::sync::OnceLock<Arc<crate::karaoke::KaraokeEngine>>,
    /// One turn per video id being resolved ([`resolve_turn`]). Several things prime the next
    /// track at the same moment (a track start, the autoplay extension, a playlist fill, the
    /// shuffle top-up), and each used to send its own `/player` for it, two or three per skip.
    resolving: std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The generation of the `start_current` still resolving or loading its track, 0 when none
    /// ([`LoadInFlight`]). While it equals `generation`, the queue points at a track mpv has not
    /// loaded yet and mpv's file is the one the queue left: its end, its failure and anything
    /// appended behind it are not the queue's.
    loading: AtomicU64,
}

/// A position handed to the OS media controls. Every one is a broadcast that wakes each media
/// widget on the desktop, so only news is sent.
#[derive(Clone, Copy)]
struct MediaPush {
    playing: bool,
    pos: f64,
    speed: f64,
    at: std::time::Instant,
}

impl MediaPush {
    fn new(playing: bool, pos: f64, speed: f64) -> Self {
        Self { playing, pos, speed, at: std::time::Instant::now() }
    }

    /// Whether `pos` is news: play or pause, or a position the controls would not count to by
    /// themselves (a seek, a stall). MPRIS counts on in the vendored souvlaki. Windows' and
    /// macOS's controls are not trusted to and hear it every 3 seconds as well.
    fn due(&self, playing: bool, pos: f64) -> bool {
        let ran = if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        playing != self.playing
            || (pos - self.pos - ran * self.speed).abs() > 1.0
            || (cfg!(not(target_os = "linux")) && ran >= 3.0)
    }
}

/// Repeat mode for the queue. Serialized lowercase for the UI + `queue_json`.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// The mode a press of the repeat button moves to.
    fn next(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

/// Which queue a background playlist walk ([`AppState::fill_playlist`]) is filling: the one that's
/// playing, that one shuffled (its pages go in together, so the order is dealt once), or an "Add to
/// queue" block (whose pages keep their order and carry the block's label).
enum Fill {
    Playing,
    Shuffled,
    Queued(Option<String>),
}

/// The rest of a playlist whose first songs are here: the next page's token, and how many songs
/// YouTube says the whole list has (0: it did not say).
#[derive(Clone, Debug, PartialEq)]
pub struct Rest {
    pub token: String,
    pub total: usize,
}

/// How long a shuffle waits for the song it opens on before it opens on one it has.
const OPENER_WAIT: Duration = Duration::from_secs(2);

/// Canonical persisted account selection. `data_sync_id` drives request delegation; every display
/// field beside it belongs to that same identity. `account_json` and the legacy `data_sync_id`
/// setting are written only as atomic projections of this model.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct SelectedIdentity {
    #[serde(default)]
    data_sync_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    handle: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    has_multiple_identities: bool,
    /// A brand channel's `pageId`, for the watch-history ping (#736). Absent on a channel picked
    /// before this existed, until it is picked again.
    #[serde(default)]
    page_id: Option<String>,
    /// The Google account behind the channel ([`Db::upsert_account`] finds its older rows by it).
    /// Absent on an account signed in before this existed, until its next keep-alive.
    #[serde(default)]
    google_id: Option<String>,
}

pub enum SignInOutcome {
    Complete,
    SelectionRequired,
}

impl SelectedIdentity {
    fn from_account_info(info: AccountInfo, has_multiple_identities: bool) -> Option<Self> {
        Some(Self {
            data_sync_id: info.data_sync_id,
            name: Some(info.name?),
            handle: info.handle,
            email: info.email,
            thumbnail: info.thumbnail,
            channel_id: info.channel_id,
            has_multiple_identities,
            page_id: None,
            google_id: info.google_id,
        })
    }

    fn from_identity(
        identity: &AccountIdentity,
        refreshed: AccountInfo,
        has_multiple_identities: bool,
    ) -> Self {
        Self {
            data_sync_id: Some(identity.data_sync_id.clone()),
            name: refreshed.name.or_else(|| Some(identity.name.clone())),
            handle: refreshed.handle.or_else(|| identity.handle.clone()),
            email: refreshed.email.or_else(|| identity.email.clone()),
            thumbnail: refreshed.thumbnail.or_else(|| identity.thumbnail.clone()),
            channel_id: refreshed.channel_id.or_else(|| identity.channel_id.clone()),
            has_multiple_identities,
            page_id: identity.page_id.clone(),
            google_id: refreshed.google_id,
        }
    }

    fn account_json(&self, signed_in: bool) -> serde_json::Value {
        serde_json::json!({
            "signedIn": signed_in,
            "name": self.name,
            "handle": self.handle,
            "email": self.email,
            "thumbnail": self.thumbnail,
            "channelId": self.channel_id,
            "canSwitch": self.has_multiple_identities,
        })
    }

    fn as_account_identity(&self) -> Option<AccountIdentity> {
        Some(AccountIdentity {
            name: self.name.clone().unwrap_or_default(),
            handle: self.handle.clone(),
            email: self.email.clone(),
            thumbnail: self.thumbnail.clone(),
            channel_id: self.channel_id.clone(),
            data_sync_id: self.data_sync_id.clone()?,
            page_id: self.page_id.clone(),
            is_selected: false,
        })
    }
}

fn selected_identity_from_db(db: &Db) -> Option<SelectedIdentity> {
    db.get_setting("selected_identity_json")
        .and_then(|json| serde_json::from_str::<SelectedIdentity>(&json).ok())
        .filter(|identity| identity.name.is_some() || identity.data_sync_id.is_some())
        .or_else(|| {
            let account = db
                .get_setting("account_json")
                .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())?;
            let string = |key: &str| {
                account
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            };
            Some(SelectedIdentity {
                data_sync_id: db.get_setting("data_sync_id").filter(|id| !id.is_empty()),
                name: string("name"),
                handle: string("handle"),
                email: string("email"),
                thumbnail: string("thumbnail"),
                channel_id: string("channelId"),
                has_multiple_identities: account
                    .get("canSwitch")
                    .and_then(serde_json::Value::as_bool)
                    // Pre-switcher account_json has no flag. Keep the action discoverable until
                    // the startup identity refresh determines whether this legacy user has one
                    // channel or several.
                    .unwrap_or(true),
                page_id: None,
                google_id: None,
            })
        })
}

/// The channel choice a sign-in with `cookie` may keep: this Google account's own. The active
/// account's when the cookie is its session (a re-login, a heal), a saved row's when it is an
/// account signed in here before, none for a new one. The active projection alone handed account
/// A's channel to account B on Add account, and when B's channel list came back empty that id was
/// forced through `account_menu` and YouTube answered 400.
fn persisted_choice(db: &Db, cookie: &str) -> (Option<SelectedIdentity>, Option<String>) {
    let key = crate::db::account_key(cookie);
    if key.is_some() && key == db.get_setting("active_account") {
        let identity = selected_identity_from_db(db);
        let id = identity
            .as_ref()
            .and_then(|identity| identity.data_sync_id.clone())
            .or_else(|| db.get_setting("data_sync_id").filter(|id| !id.is_empty()));
        return (identity, id);
    }
    let Some(saved) = key.and_then(|key| db.get_account(&key)) else { return (None, None) };
    let identity = saved
        .selected_identity_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<SelectedIdentity>(json).ok())
        .filter(|identity| identity.name.is_some() || identity.data_sync_id.is_some());
    let id = identity
        .as_ref()
        .and_then(|identity| identity.data_sync_id.clone())
        .or(saved.data_sync_id)
        .filter(|id| !id.is_empty());
    (identity, id)
}

fn auth_selection_pending(db: &Db) -> bool {
    db.get_setting("account_selection_pending").as_deref() == Some("true")
}

/// Startup compatibility: prefer the canonical model, then fall back to the pre-switcher setting.
pub fn persisted_data_sync_id(db: &Db) -> Option<String> {
    selected_identity_from_db(db)
        .and_then(|identity| identity.data_sync_id)
        .or_else(|| db.get_setting("data_sync_id").filter(|id| !id.is_empty()))
}

/// The selected brand channel's `(data_sync_id, pageId)`, for the transport's `Session` (#736).
pub fn persisted_page_id(db: &Db) -> Option<(String, String)> {
    let selected = selected_identity_from_db(db)?;
    Some((selected.data_sync_id?, selected.page_id?))
}

fn identity_selection_key(data_sync_id: &str) -> String {
    let mut hasher = DefaultHasher::new();
    "limusic-account-identity-v1".hash(&mut hasher);
    data_sync_id.hash(&mut hasher);
    format!("identity-{:016x}", hasher.finish())
}

fn identity_snapshot(identity: &AccountIdentity, selected: bool) -> serde_json::Value {
    serde_json::json!({
        "selectionKey": identity_selection_key(&identity.data_sync_id),
        "name": identity.name,
        "handle": identity.handle,
        "email": identity.email,
        "thumbnail": identity.thumbnail,
        "channelId": identity.channel_id,
        "selected": selected,
    })
}

#[derive(Default)]
struct QueueState {
    items: Vec<SongItem>,
    current: usize,
    /// Pre-shuffle order snapshot. `Some(..)` ⇔ shuffle is ON; restored on shuffle-off.
    shuffle_orig: Option<Vec<SongItem>>,
    /// The song a shuffle opened on while the page it is on is still being walked to
    /// ([`AppState::opener`]): that page leaves it out of the queue.
    opened_on: Option<String>,
    /// Dynamic shuffle: shuffle, plus suggestions off the playlist's radio lined up between its
    /// tracks ([`interleave_suggestions`]). Only ever true while `shuffle_orig` is `Some`.
    dynamic: bool,
    /// Listen Together guest: the host's shuffle, for the button only (#603). A guest's own
    /// queue never shuffles.
    room_shuffle: bool,
    /// Listen Together guest: the repeat this user had before the room's replaced it, put back
    /// on leaving.
    own_repeat: Option<RepeatMode>,
    /// Listen Together guest: every row is the room's, so the ones above the playing track are what
    /// this guest heard in it (#971). Unset on joining, where they are the guest's own queue.
    room_rows: bool,
    /// The queue (`epoch`) a suggestion fetch is out for, so a track start doesn't send a second.
    suggest_inflight: Option<u64>,
    /// The anchor whose radio page had nothing new for this queue (`epoch`, video id). Asking again
    /// from the same anchor returns the same page, so the next fetch waits for a new one.
    suggest_dry: Option<(u64, String)>,
    repeat: RepeatMode,
    /// Radio playlist id for autoplay continuation: `RDAMPL<plId>` when the queue came from a
    /// playlist/album, `None` otherwise (autoplay then seeds `RDAMVM<last video>`, so long
    /// sessions drift with what's actually playing, like YTM's).
    radio_seed: Option<String>,
    /// Human name of what seeded the queue (playlist/album title, "<song> Radio") — the queue
    /// panel's "Next from: …" header. Pure display metadata.
    source_name: Option<String>,
    /// The playlist this queue was started from, exactly as the page passed it. What the player's
    /// "Remove from this playlist" writes to, so the action only exists while a playlist is what
    /// is actually playing. `None` for radios, single songs and a mirrored guest queue.
    source_id: Option<String>,
    /// This queue is a radio: YouTube generated every upcoming track, so "Add to queue" goes ahead
    /// of them rather than behind a feed the user never asked to finish ([`enqueue_at`]).
    radio: bool,
    /// `play_song` is fetching this queue's radio right now (the generation it did it for). The
    /// autoplay early trigger fires from `start_current` while such a queue is still its single
    /// seed track, so without this hold both paths request the same `RDAMVM…` page at the same
    /// moment and the queue ends up holding it twice (issue #255).
    hydrating: Option<u64>,
    /// The queue index we've already appended to mpv for gapless lookahead (if any).
    lookahead_loaded: Option<usize>,
    karaoke_cur: Option<crate::karaoke::PrepareRequest>,
    karaoke_next: Option<crate::karaoke::PrepareRequest>,
    karaoke_next2: Option<crate::karaoke::PrepareRequest>,
    lookahead_is_karaoke: bool,
    lookahead_karaoke_model: Option<karaoke::models::ModelId>,
    current_is_karaoke: bool,
    current_karaoke_model: Option<karaoke::models::ModelId>,
    /// Which client served the currently-loaded track (for the WEB_REMIX-403 feedback). context/06.
    current_client: Option<String>,
    /// The client that served the primed lookahead track — promoted to `current_client` on a
    /// gapless advance so the failure feedback still knows the client.
    lookahead_client: Option<String>,
    /// [`PlaybackData::loudness_db`] of the currently-loaded track, kept so toggling normalization
    /// can retune what is already playing instead of waiting for the next one (#298).
    current_loudness_db: Option<f64>,
    /// The same for the primed lookahead. mpv's `af` is global, so the gain can't ride
    /// along with the appended entry: it's computed and applied when the gapless advance is
    /// observed. Outer `Option` is "a lookahead is primed", inner is "YouTube told us a loudness".
    lookahead_loudness_db: Option<Option<f64>>,
    /// Watch-history ping for the current track + the primed lookahead's (promoted on a gapless
    /// advance, mirroring current/lookahead_client). context/01 §registerPlayback.
    playback_ping: Option<PlaybackPing>,
    lookahead_playback_ping: Option<PlaybackPing>,
    /// Content Playback Nonce for the current play. context/01. (The "already pinged" latch that
    /// used to live beside it is `AppState::history_pinged`.)
    cpn: String,
    /// Latest mpv-reported track duration (secs), for the history-ping threshold.
    duration: f64,
    /// The current track is a broadcast on air (#424). Its deck carries the live file options, so
    /// nothing is primed behind it (seeks into it are the player's to refuse, see `Player::seek`).
    /// Only a `load` sets it; a gapless advance can't land on one.
    live: bool,
    /// Last videoId we re-resolved after a playback failure — guards the one-shot retry in
    /// `on_track_failed` against a retry loop when the retried stream dies too.
    retried: Option<String>,
    /// The track `on_starving` reloaded from a fresh URL, and how many times this play. Cleared
    /// with `retried`, so the budget is per play of a track.
    starved: Option<(String, u8)>,
    /// The queue this one replaced, for Previous at the head of a fresh queue.
    prev_context: Option<PrevContext>,
    /// Which queue this is. Bumped only when a different one replaces it (a playlist, a song, a
    /// restored context, a Listen Together rebuild), never by a skip within it, unlike
    /// `AppState::generation`, which moves on every load. `fill_playlist` checks this one: a skip
    /// during the walk used to stop it for good, leaving a shuffled 4,000-track playlist playing
    /// out of its first page or two (issue #316).
    epoch: u64,
    /// How often [`AppState::play_tracks`] was asked. It can wait for a shuffle's first song before
    /// it replaces the queue, and by then only the last one asked may ([`AppState::opener`]).
    asked: u64,
    /// The ids a playlist `/next` has already paired in queue `.0`, so a playlist played in order
    /// asks once per window, not once per track (`refresh_playlist_twins`, #542).
    paired: (u64, HashSet<String>),
    /// The ids the pointer has been on in queue `.0`, so turning shuffle on partway knows which of
    /// the rows behind the playing one were passed over and still have their turn to come.
    /// shortcut: not saved, so after a restart every row before the playing one counts as unplayed;
    /// save it with the queue if replays after a restart bother anyone.
    played: (u64, HashSet<String>),
}

/// What was playing before a click replaced the whole queue, so Previous can go back to it.
///
/// Clicking a song outside the queue (a search result, a card) throws the queue away and starts a
/// one-track one, which left Previous with nothing behind it to reach: it restarted a track the
/// user had been listening to for two seconds. Keeping the outgoing queue means that press goes
/// where they expect, and the restored queue still has its own order, shuffle and radio behind it.
///
/// ponytail: one level deep. Two presses don't walk back two contexts; make it a bounded Vec if
/// anyone asks, the snapshot is already the whole of what a restore needs.
struct PrevContext {
    items: Vec<SongItem>,
    current: usize,
    shuffle_orig: Option<Vec<SongItem>>,
    dynamic: bool,
    radio_seed: Option<String>,
    source_name: Option<String>,
    source_id: Option<String>,
    radio: bool,
    played: HashSet<String>,
    /// Where mpv had got to, so the track resumes instead of starting over.
    position: f64,
}

impl QueueState {
    /// Forget the primed next track and its karaoke marks, so an EOF loads it explicitly instead
    /// of trusting a preload that is gone. True if one was primed (the caller clears the player).
    fn forget_lookahead(&mut self) -> bool {
        let primed = self.lookahead_loaded.take().is_some();
        self.lookahead_is_karaoke = false;
        self.lookahead_karaoke_model = None;
        primed
    }

    /// Listen Together guest: the queue is the host's from here on, which says neither where it came
    /// from nor how it was shuffled. A guest never autoplays, and Previous doesn't reach back into
    /// the queue from before joining. True if a next song was primed (the caller clears the player).
    fn leave_own_context(&mut self) -> bool {
        self.epoch += 1;
        self.prev_context = None;
        self.shuffle_orig = None;
        self.dynamic = false;
        self.radio = false;
        self.radio_seed = None;
        self.source_name = None;
        self.source_id = None;
        self.forget_lookahead()
    }

    /// A `load` just replaced mpv's playlist with the current track: nothing is primed behind it,
    /// and the karaoke slots name only it.
    fn loaded(&mut self, cur: crate::karaoke::PrepareRequest) {
        self.forget_lookahead();
        self.karaoke_cur = Some(cur);
        self.karaoke_next = None;
        self.karaoke_next2 = None;
    }

    /// Whether the song at `next` is the one after the playing one on the same album. Shuffled they
    /// only met by chance, and an album on repeat does not run into its own start.
    fn runs_into(&self, next: usize) -> bool {
        if self.shuffle_orig.is_some() || next != self.current + 1 {
            return false;
        }
        let (Some(a), Some(b)) = (self.items.get(self.current), self.items.get(next)) else {
            return false;
        };
        match (&a.album_id, &b.album_id) {
            (Some(a), Some(b)) => a == b,
            // A song on this computer has no id for its album.
            _ => a.album.is_some() && a.album == b.album,
        }
    }

    /// What the shuffle button shows.
    fn shows_shuffle(&self) -> bool {
        self.shuffle_orig.is_some() || self.room_shuffle
    }

    fn knows_album(&self) -> bool {
        self.items.get(self.current).is_some_and(|i| i.album.is_some())
    }

    /// Take one row out of the queue, and its copy out of the pre-shuffle snapshot, or turning
    /// shuffle off rebuilds the queue with it back in. Matched whole, so of two copies of a song
    /// (two playlist rows, different `set_video_id`) the right one goes. Never by video id alone:
    /// adds carried into a shuffled `play_tracks` are not in the snapshot, and one that is also in
    /// the playlist would take the playlist's row with it. `current` is the caller's to fix.
    fn remove_row(&mut self, index: usize) -> SongItem {
        let item = self.items.remove(index);
        self.forget_rows(std::slice::from_ref(&item));
        item
    }

    /// [`Self::remove_row`]'s half on the snapshot: one row of it for each one `gone`.
    fn forget_rows(&mut self, gone: &[SongItem]) {
        let Some(orig) = self.shuffle_orig.as_mut() else { return };
        let mut left: HashMap<&str, Vec<&SongItem>> = HashMap::new();
        for item in gone {
            left.entry(&item.video_id).or_default().push(item);
        }
        orig.retain(|s| {
            let Some(same) = left.get_mut(s.video_id.as_str()) else { return true };
            let at = same.iter().position(|g| *g == s);
            at.map(|at| same.swap_remove(at)).is_none()
        });
    }

    /// Take out every row `pick` names but the playing one, which stays where it is, and move
    /// `current` and the primed index with the rows. None when nothing went, else whether the
    /// primed next track did.
    fn remove_rows(&mut self, pick: impl Fn(usize, &SongItem) -> bool) -> Option<bool> {
        let (current, primed) = (self.current, self.lookahead_loaded);
        let mut gone = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for (i, item) in std::mem::take(&mut self.items).into_iter().enumerate() {
            if i == current || !pick(i, &item) {
                kept.push(item);
                continue;
            }
            if i < current {
                self.current -= 1;
            }
            // Compared against the recorded index, not `current + 1`, so a primed repeat-all wrap
            // target is caught. Past the removed row, it is the same song one place up.
            match primed {
                Some(p) if p == i => self.lookahead_loaded = None,
                Some(p) if p > i => self.lookahead_loaded = self.lookahead_loaded.map(|l| l - 1),
                _ => {}
            }
            gone.push(item);
        }
        self.items = kept;
        self.forget_rows(&gone);
        (!gone.is_empty()).then(|| primed.is_some() && self.lookahead_loaded.is_none())
    }

    /// [`move_steps`] for the rows still to play. Playback may have moved on since they were
    /// picked: the slot is never before the next song, or the first of them stays behind the rest.
    fn steps_to(&self, mut rows: Vec<usize>, slot: usize) -> Vec<(usize, usize)> {
        rows.retain(|&r| r > self.current);
        move_steps(rows, slot.max(self.current + 1))
    }

    /// Move upcoming rows one at a time (`from`, then `to`); one that names the playing row, the
    /// history or no row is left out. Whether anything moved.
    fn move_rows(&mut self, steps: &[(usize, usize)]) -> bool {
        let upcoming = self.current + 1..self.items.len();
        let mut moved = false;
        for &(from, to) in
            steps.iter().filter(|(f, t)| upcoming.contains(f) && upcoming.contains(t))
        {
            let mut item = self.items.remove(from);
            // A track you put somewhere yourself is yours: switching Autoplay off no longer takes
            // it, and the panel stops drawing it under the Autoplay divider.
            item.autoplay = false;
            self.items.insert(to, item);
            moved |= from != to;
        }
        moved
    }

    /// `on_starving` wants another fresh link for `vid`: which one this is (from 1), or `None` once
    /// this play has had [`MAX_STARVE_RELOADS`].
    fn starve_reload(&mut self, vid: &str) -> Option<u8> {
        let n = match &self.starved {
            Some((id, n)) if id == vid => *n,
            _ => 0,
        };
        (n < MAX_STARVE_RELOADS).then(|| {
            self.starved = Some((vid.to_owned(), n + 1));
            n + 1
        })
    }

    /// Move the play pointer within the same queue.
    fn seek_to(&mut self, index: usize) {
        if self.played.0 != self.epoch {
            self.played = (self.epoch, HashSet::new());
        }
        if let Some(left) = self.items.get(self.current) {
            self.played.1.insert(left.video_id.clone());
        }
        self.current = index;
        // Every advance and every jump routes through here, which makes it the one place the
        // one-retry marker can go stale. Without this it is "retried once, ever": a track that
        // was retried in the morning gets no retry tonight.
        self.retried = None;
        self.starved = None;
        // Past the head, Previous has a track of its own, and coming back to the head later (a
        // repeat-all wrap, a click on the first row) must not swap this queue for a stale one.
        if index > 0 {
            self.prev_context = None;
        }
    }

    /// Make way for a manual add of `ids`. "Prevent duplicates" (`dedupe`) is a *move*, not a
    /// reject: every existing copy goes, and the caller puts the tracks in at their new place.
    /// Setting or not, a copy already waiting in the manual block is moved, never doubled. Returns
    /// whether anything went.
    fn drop_copies(&mut self, ids: &HashSet<&str>, dedupe: bool) -> bool {
        let mut removed = dedupe && drop_duplicates(&mut self.items, &mut self.current, ids);
        removed |= drop_manual_copies(&mut self.items, self.current, ids);
        if removed {
            if let Some(orig) = self.shuffle_orig.as_mut() {
                // Off the snapshot too, or turning shuffle off rebuilds the queue with them.
                let kept: HashSet<&str> = self.items.iter().map(|i| i.video_id.as_str()).collect();
                orig.retain(|i| kept.contains(i.video_id.as_str()));
            }
        }
        removed
    }

    /// Put `song` right behind the playing track, ahead of every Play next, and answer its place:
    /// the playing track's own when it is that song already.
    fn cut_in(&mut self, song: SongItem, dedupe: bool) -> usize {
        let playing = self.items.get(self.current).map(|i| i.video_id.clone());
        if playing.as_deref() == Some(song.video_id.as_str()) {
            return self.current;
        }
        self.drop_copies(&HashSet::from([song.video_id.as_str()]), dedupe);
        if let Some(orig) = self.shuffle_orig.as_mut() {
            // Behind the same track here, not at the end as an add is: it is about to play, and
            // turning shuffle off carries on from where it sits. Dynamic shuffle's suggestions are
            // not in the snapshot: behind the last track played that is.
            let played = &self.items[..(self.current + 1).min(self.items.len())];
            let at = (played.iter().rev())
                .find_map(|p| orig.iter().position(|i| i.video_id == p.video_id));
            orig.insert(at.map_or(0, |i| i + 1), song.clone());
        }
        let at = (self.current + 1).min(self.items.len());
        self.items.insert(at, song);
        at
    }

    /// Set this queue aside so Previous can come back to it. `position` is mpv's.
    ///
    /// Takes `items`, `shuffle_orig` and `dynamic` rather than cloning them, so this may only be
    /// called from a caller that replaces them immediately afterwards, which is exactly what a
    /// queue replacement is. Anything that reads them (`shuffle_orig.is_some()` and `dynamic` for
    /// sticky shuffle, `upcoming_queued` for the carried manual adds) has to read them before this.
    fn keep_context(&mut self, position: f64) {
        // A new queue is a new play even of the same song (play it again from a card), so it gets
        // fresh links again. Not cleared by a load: a reload must not refill its own budget.
        self.starved = None;
        if self.items.is_empty() {
            return;
        }
        // Clamped, so `restore_context` can index with it: a queue whose tail was trimmed under a
        // pointer sitting on it would otherwise be a panic hours later, in an unrelated press.
        let current = self.current.min(self.items.len() - 1);
        let (epoch, played) = std::mem::take(&mut self.played);
        self.prev_context = Some(PrevContext {
            items: std::mem::take(&mut self.items),
            current,
            shuffle_orig: self.shuffle_orig.take(),
            dynamic: std::mem::take(&mut self.dynamic),
            radio_seed: self.radio_seed.take(),
            source_name: self.source_name.take(),
            source_id: self.source_id.take(),
            radio: self.radio,
            played: if epoch == self.epoch { played } else { HashSet::new() },
            position,
        });
    }

    /// Empty the queue, every track and what it came from, keeping it as the context Back to
    /// restores (at `position` in the track that was playing). The repeat and the modes stay: they
    /// are the user's, not the queue's. False when there was nothing to clear.
    fn clear(&mut self, position: f64) -> bool {
        if self.items.is_empty() {
            return false;
        }
        // `keep_context` takes the shuffle order and dynamic with the queue; the mode stays on.
        let (shuffled, dynamic) = (self.shuffle_orig.is_some(), self.dynamic);
        self.keep_context(position);
        self.shuffle_orig = shuffled.then(Vec::new);
        self.dynamic = dynamic;
        self.current = 0;
        self.epoch += 1;
        self.lookahead_loaded = None;
        self.hydrating = None;
        self.radio = false;
        self.retried = None;
        self.duration = 0.0;
        self.live = false;
        true
    }

    /// Put a kept queue back. Returns the track to start and where to resume it.
    fn restore_context(&mut self, prev: PrevContext) -> (String, f64) {
        let video_id = prev.items[prev.current].video_id.clone();
        self.items = prev.items;
        self.epoch += 1;
        self.played = (self.epoch, prev.played);
        self.current = prev.current;
        self.shuffle_orig = prev.shuffle_orig;
        self.dynamic = prev.dynamic;
        self.radio_seed = prev.radio_seed;
        self.source_name = prev.source_name;
        self.source_id = prev.source_id;
        self.radio = prev.radio;
        self.lookahead_loaded = None; // mpv's primed next belongs to the queue we just dropped
        self.hydrating = None; // as does any radio still being fetched for it
        self.retried = None;
        self.starved = None;
        (video_id, prev.position)
    }

    /// The last row a suggestion can't go in front of: the track after the playing one, whether or
    /// not it's primed yet. A prime still resolving would land on a row that's no longer next and
    /// be thrown away, leaving nothing primed. Further on when the lookahead sits further on.
    fn suggestion_pivot(&self) -> usize {
        let primed = self.lookahead_loaded.filter(|&i| i > self.current).unwrap_or(self.current);
        primed.max(self.current + 1)
    }

    fn shuffle_mode(&self) -> Shuffle {
        match (self.shuffle_orig.is_some(), self.dynamic) {
            (false, _) => Shuffle::Off,
            (true, false) => Shuffle::On,
            (true, true) => Shuffle::Dynamic,
        }
    }

    /// Dynamic shuffle draws on the radio of the playlist or album that's playing. A radio, a mix
    /// or a queue started from one song is all suggestions already, and a playlist on this machine
    /// or a local album has no radio to draw on, so those keep the two-state button.
    fn dynamic_allowed(&self) -> bool {
        !self.radio
            && self.radio_seed.is_some()
            && self.source_id.is_some()
            && !is_mix(self.source_id.as_deref())
    }

    /// Move the playlist's rows before the playing one that this queue never played behind it, for
    /// shuffle to deal out with the rest: starting at track 55 and then turning shuffle on means
    /// the whole playlist, not what's left of it. What was played stays in front, as history.
    fn take_back_unplayed(&mut self, whole: bool) {
        // A radio is no playlist: what's behind the playing song was passed over on purpose.
        if self.radio {
            return;
        }
        let none = HashSet::new();
        let played = if self.played.0 == self.epoch { &self.played.1 } else { &none };
        // By either version: the music video setting may have swapped a row since it played.
        let heard = |i: &SongItem| {
            played.contains(&i.video_id)
                || i.counterpart.as_ref().is_some_and(|other| played.contains(other))
        };
        let playing = self.items[self.current].video_id.clone();
        let rest = self.items.split_off(self.current);
        let (back, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|i| takes_suggestion(i, whole) && i.video_id != playing && !heard(i));
        self.current = kept.len();
        self.items = kept;
        self.items.extend(rest);
        self.items.extend(back);
    }

    /// Move shuffle to `next`. Turning it on snapshots the order and shuffles what's still to
    /// play, the playlist's rows that were passed over included; on to dynamic only marks the
    /// queue, the suggestions arrive with their fetch ([`AppState::top_up_suggestions`]). Turning it off restores the snapshot, which never holds
    /// a suggestion, so they all go with it. Returns whether anything changed.
    fn set_shuffle(&mut self, next: Shuffle, whole: bool) -> bool {
        let cur = self.shuffle_mode();
        if cur == next || self.items.is_empty() {
            return false;
        }
        match (cur, next) {
            (Shuffle::Off, _) => {
                self.shuffle_orig = Some(self.items.clone());
                self.take_back_unplayed(whole);
                let current = self.current;
                shuffle_upcoming(&mut self.items, current, whole);
            }
            (_, Shuffle::Off) => {
                let mut orig = self.shuffle_orig.take().unwrap_or_default();
                let playing = self.items[self.current].clone();
                // What's playing stays playing. A suggestion isn't in the snapshot, and without
                // this `unshuffled` would point the queue at whichever row sits at its index
                // there while mpv carries on with the suggestion. It goes in behind the last of
                // the playlist's own tracks to play, so the playlist carries on from there.
                if !orig.iter().any(|i| i.video_id == playing.video_id) {
                    let at = self.items[..self.current]
                        .iter()
                        .rev()
                        .find(|i| !i.suggested)
                        .and_then(|prev| orig.iter().position(|o| o.video_id == prev.video_id))
                        .map_or(0, |p| p + 1);
                    orig.insert(at, playing.clone());
                }
                // The shuffled prefix (through the playing track) is what's already been played:
                // the restored order must not offer any of it again.
                let heard: HashSet<String> =
                    self.items[..=self.current].iter().map(|i| i.video_id.clone()).collect();
                let (items, idx) = unshuffled(orig, &heard, &playing.video_id, self.current);
                self.items = items;
                self.current = idx;
            }
            (Shuffle::Dynamic, Shuffle::On) => {
                retain_upcoming(self, |i| !i.suggested);
            }
            // On to dynamic: nothing to move until the suggestions arrive.
            _ => {}
        }
        self.dynamic = next == Shuffle::Dynamic;
        if self.dynamic {
            // Turned on afresh: the queue may have changed since an anchor's page came back with
            // nothing new for it (a manual add that held its one song, since removed).
            self.suggest_dry = None;
        }
        true
    }
}

/// The shuffle button's three states, in the order it cycles through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shuffle {
    Off,
    On,
    /// Shuffle, plus suggestions off the playlist's radio between its tracks.
    Dynamic,
}

impl Shuffle {
    pub fn parse(mode: &str) -> Option<Self> {
        match mode {
            "off" => Some(Self::Off),
            "on" => Some(Self::On),
            "dynamic" => Some(Self::Dynamic),
            _ => None,
        }
    }
}

/// How long a resolved googlevideo URL is treated as usable. YouTube's links last about six hours;
/// four is the conservative margin, and the cost of guessing low is one extra resolve.
const VIDEO_URL_TTL_SECS: i64 = 4 * 60 * 60;

/// How many resolved URLs are kept. Small on purpose: the map exists so a reopen and a replay are
/// free, not to be a download cache.
const VIDEO_URL_CAP: usize = 8;

/// How far into a track Previous stops meaning "go back" and starts meaning "start this one over".
const PREV_REWIND_SECS: f64 = 3.0;

/// Fresh links `on_starving` asks for per play of a track: one in the usual client order, then one
/// past WEB_REMIX if that is what starved again. Each costs a `/player` call from the user's IP, so
/// a network too slow for every link stutters on instead of asking again.
const MAX_STARVE_RELOADS: u8 = 2;

type VideoUrls = std::collections::HashMap<String, (String, i64)>;

fn put_url(map: &mut VideoUrls, id: &str, url: String, now: i64) {
    if map.len() >= VIDEO_URL_CAP {
        map.clear();
    }
    map.insert(id.to_owned(), (url, now + VIDEO_URL_TTL_SECS));
}

fn get_url(map: &VideoUrls, id: &str, now: i64) -> Option<String> {
    let (url, expires_at) = map.get(id)?;
    (*expires_at > now).then(|| url.clone())
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        it: InnerTube,
        clients: Clients,
        player: Player,
        db: Arc<Db>,
        app: App,
        orchestrator: Arc<Orchestrator>,
        lt: Arc<LtSession>,
        link: Arc<LinkSession>,
        friends: Arc<FriendsSession>,
        cache_dir: std::path::PathBuf,
        data_dir: std::path::PathBuf,
        media: Option<MediaHandle>,
        discord: Option<DiscordHandle>,
        lastfm: crate::lastfm::LastfmHandle,
    ) -> Self {
        let equalizer = Equalizer::read(db.get_setting(crate::equalizer::KEY).as_deref()).into();
        let karaoke_vocals = saved_karaoke_vocals(&db).into();
        AppState {
            it,
            clients,
            player,
            db,
            app,
            orchestrator,
            lt,
            link,
            friends,
            cache_dir,
            data_dir,
            media,
            discord,
            lastfm,
            queue: Mutex::new(QueueState::default()),
            playback_effects: Mutex::new(()),
            held_tempo: Default::default(),
            equalizer,
            equalizer_original: AtomicBool::new(false),
            equalizer_apply: Default::default(),
            karaoke_vocals,
            karaoke_vocals_apply: Default::default(),
            crossfade_hold: AtomicBool::new(false),
            crossfade_apply: Mutex::new(()),
            auth: tokio::sync::Mutex::default(),
            reload_mutex: tokio::sync::Mutex::default(),
            resolving: Default::default(),
            loading: AtomicU64::new(0),
            history_pinged: AtomicBool::new(false),
            listen: std::sync::Mutex::default(),
            watch: std::sync::Mutex::new(Watch::new(String::new(), std::time::Instant::now())),
            offtopic: Default::default(),
            is_playing: AtomicBool::new(false),
            auto_pause_enabled: AtomicBool::new(false),
            external_audio: AtomicBool::new(false),
            auto_paused: AtomicBool::new(false),
            auto_pause_gen: AtomicU64::new(0),
            slept: AtomicU64::new(u64::MAX),
            sleep_timer: std::sync::Mutex::new(None),
            remote_on: AtomicBool::new(false),
            remote_gen: AtomicU64::new(0),
            remote_sent: std::sync::Mutex::default(),
            remote_hold: std::sync::Mutex::default(),
            link_unheard: AtomicBool::new(false),
            lt_follow: Default::default(),
            lt_loaded: Default::default(),
            lt_stepping: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            rate_epoch: AtomicU64::new(0),
            comments: std::sync::Mutex::new(innertube::CommentsSession::default()),
            pending_seek: std::sync::Mutex::new(None),
            video_urls: std::sync::Mutex::new(std::collections::HashMap::new()),
            latest_position: AtomicU64::new(0),
            last_pos_persist: AtomicU64::new(0),
            last_media_push: AtomicU64::new(0),
            last_media_state: std::sync::Mutex::new(None),
            last_queue_fingerprint: AtomicU64::new(0),
            last_persisted_fingerprint: AtomicU64::new(0),
            karaoke: std::sync::OnceLock::new(),
        }
    }

    /// The covers directory, alongside the SQLite file (not inside the audio cache: "Clear caches"
    /// must not wipe artwork that only a full re-tag would regenerate).
    pub fn covers_dir(&self) -> std::path::PathBuf {
        self.data_dir.join("covers")
    }

    /// The native lyric editor's drafts, one JSON file per song.
    pub fn drafts_dir(&self) -> std::path::PathBuf {
        self.data_dir.join("lyric-drafts")
    }

    /// The AI filter's two downloaded lists (`aifilter`).
    pub fn ai_lists_dir(&self) -> std::path::PathBuf {
        crate::aifilter::dir(&self.data_dir)
    }

    /// Remember where the loopback video proxy should fetch `id` from.
    pub fn put_video_url(&self, id: &str, url: String) {
        let Ok(mut map) = self.video_urls.lock() else { return };
        put_url(&mut map, id, url, crate::db::now_secs());
    }

    pub fn video_url(&self, id: &str) -> Option<String> {
        let map = self.video_urls.lock().ok()?;
        get_url(&map, id, crate::db::now_secs())
    }

    /// Drop a remembered URL the `<video>` element could not load. A googlevideo link that has
    /// expired early, or been revoked, looks exactly like this from the webview, and without this
    /// the cache would keep handing back the dead one until its TTL ran out.
    pub fn forget_video_url(&self, id: &str) {
        if let Ok(mut map) = self.video_urls.lock() {
            map.remove(id);
        }
    }

    /// Give the player `video_id`'s music video for the audio file it was handed as `audio_url`,
    /// when this window draws videos itself (nativevideo.rs) and the user has music videos on.
    /// Detached: the resolve is a `/player` round trip, and the audio never waits on a picture.
    fn attach_video(self: &Arc<Self>, video_id: &str, is_video: bool, audio_url: &str) {
        if !is_video
            || !self.app.native_video()
            || crate::local::is_local_song(video_id)
            || self.db.get_setting("music_videos").as_deref() != Some("true")
        {
            return;
        }
        let (st, id, audio) = (self.clone(), video_id.to_owned(), audio_url.to_owned());
        crate::rt::spawn(async move {
            let url = match st.video_url(&id) {
                Some(u) => u,
                None => {
                    // ponytail: 720p, the ceiling the <video> path settled on for the player view.
                    // mpv scales whatever it gets; raise it if theater mode ever shows the video.
                    let disabled = st.disabled_clients();
                    let Some(u) = st.orchestrator.resolve_video(&id, 720, &disabled).await else {
                        let _ = st.app.emit("video-failed", &id);
                        return;
                    };
                    st.put_video_url(&id, u.clone());
                    u
                }
            };
            // Through the same chunked loopback proxy as the audio, for the same reason: mpv's
            // open-ended range request is throttled to ~2x realtime (audioproxy.rs). Direct when
            // the user has a proxy, as `mpv_stream_url` does.
            let proxied = if crate::http::has_proxy() {
                None
            } else {
                crate::audioproxy::register(&url, &std::collections::HashMap::new())
            };
            st.player.set_video_for(&audio, proxied.as_deref().unwrap_or(&url));
            let _ = st.app.emit("video-ready", &id);
        });
    }

    /// mpv could not open the picture it was handed for `audio` (only the playing deck ever opens
    /// one). Drop that URL and try once more, which now goes to VISIONOS first
    /// (`Orchestrator::mark_video_failed`); a second failure within the TTL leaves the artwork.
    ///
    /// Ignored once `audio` is no longer the file playing: the open is a round trip, and a skip or
    /// a crossfade landing during it would otherwise pin the failure on the next track. A crossfade
    /// swaps decks before it sends `TrackEnded`, and events arrive in order, so by the time the
    /// next track's own failure gets here the queue has moved to it too. The old track keeps its
    /// dead URL until it next plays, fails again, and is handled then.
    pub async fn on_video_failed(self: &Arc<Self>, audio: &str) {
        if self.player.current_path().as_deref() != Some(audio) {
            tracing::debug!("video: a failed picture for a track no longer playing, ignored");
            return;
        }
        let Some(item) = self.current_item().await else { return };
        self.forget_video_url(&item.video_id);
        if self.orchestrator.mark_video_failed(&item.video_id) {
            self.attach_current_video().await;
        } else {
            // A window drawing the picture itself goes back to the artwork's layout.
            let _ = self.app.emit("video-failed", &item.video_id);
        }
    }

    /// [`Self::attach_video`] for the track already playing, when music videos were just turned on.
    pub async fn attach_current_video(self: &Arc<Self>) {
        if let (Some(item), Some(path)) = (self.current_item().await, self.player.current_path()) {
            self.attach_video(&item.video_id, item.is_video, &path);
        }
    }

    fn quality(&self) -> AudioQuality {
        match self.db.get_setting("quality").as_deref() {
            Some("LOW") => AudioQuality::Low,
            Some("AUTO") => AudioQuality::Auto,
            _ => AudioQuality::High,
        }
    }

    /// User-disabled stream clients — comma-separated setting. Also the force-fail lever for the
    /// rustypipe-solo acceptance test; `LIMUSIC_DISABLED_CLIENTS` env overrides for quick testing.
    pub fn disabled_clients(&self) -> HashSet<String> {
        let raw = std::env::var("LIMUSIC_DISABLED_CLIENTS")
            .ok()
            .or_else(|| self.db.get_setting("disabled_stream_clients"))
            .unwrap_or_default();
        raw.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
    }

    // --- auth (context/15) ------------------------------------------------------------------

    /// Sign in with the Cookie header captured from the login webview (context/15 Path A).
    ///
    /// `account_menu` validates the cookie and provides the active header. `accounts_list` then
    /// discovers every server-selectable identity. A persisted matching identity wins over
    /// Google's current default; a new multi-channel login pauses before finalization and asks the
    /// UI to choose.
    /// `expect_account` is the SAPISID the caller read before it went off to fetch `cookie`. The
    /// session heal needs it: the user can switch accounts while it exports the jar, and signing
    /// in with what it found would drag them back to the account they just left.
    pub async fn sign_in(
        &self,
        cookie: String,
        expect_account: Option<&str>,
    ) -> Result<SignInOutcome, String> {
        // Validating a cookie already in hand: a 401 here is the answer, not something to wait on
        // a heal for. `refresh_session` also reaches `sign_in` while healing, and a wait there
        // would park the healing task on the heal it is performing, holding `auth` for the whole
        // timeout.
        innertube::without_healing(self.sign_in_inner(cookie, expect_account)).await
    }

    async fn sign_in_inner(
        &self,
        cookie: String,
        expect_account: Option<&str>,
    ) -> Result<SignInOutcome, String> {
        let _turn = self.auth.lock().await;
        if let Some(expect) = expect_account {
            let live = self.it.cookie().unwrap_or_default();
            if innertube::cookie_sapisid(&live) != Some(expect) {
                return Err("The active account changed, so this sign-in was skipped.".into());
            }
        }
        let cookie = cookie.trim().to_owned();
        if innertube::cookie_sapisid(&cookie).is_none() {
            return Err("Sign-in didn't complete. Try signing in again.".into());
        }
        let previous_cookie = self.it.cookie();
        let previous_data_sync_id = self.it.data_sync_id();
        let (persisted_identity, persisted_id) = persisted_choice(&self.db, &cookie);

        self.it.set_cookie(Some(cookie.clone()));
        // Discovery must not inherit a stale/default identity. The persisted id is restored only
        // after the fresh accounts list proves that this cookie can act as it.
        self.it.set_data_sync_id(None);
        let client =
            self.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
        let active = match self.it.account_menu(client).await {
            // A valid, authenticating cookie returns the account header (name). No name means the
            // session didn't actually authenticate — reject it up front so we don't "succeed" into
            // a silently-empty library.
            Ok(i) if i.name.is_some() => i,
            Ok(_) => {
                self.restore_auth_transport(previous_cookie, previous_data_sync_id);
                return Err("That session didn't authenticate. Sign in again.".into());
            }
            // Auth didn't take (network) — roll back so we're not half-logged-in.
            Err(e) => {
                self.restore_auth_transport(previous_cookie, previous_data_sync_id);
                return Err(format!("Sign-in failed: {e}"));
            }
        };

        let active_visitor_data = active.visitor_data.clone();

        // Discovery must go out with the login-bound visitorData account_menu just handed us, not
        // the anonymous bootstrap id still sitting in the session: pairing that id with login
        // cookies is what gets accounts_list rejected, and a rejected list reads below as "this
        // Google account has one channel". Every success path persists this same value; hand the
        // old one back until then so a rolled-back sign-in isn't left holding it.
        let previous_visitor_data = self.it.visitor_data();
        if active_visitor_data.is_some() {
            self.it.set_visitor_data(active_visitor_data.clone());
        }
        // Losing the list endpoint must not regress ordinary one-channel sign-in. It only removes
        // the optional switcher for this login attempt; account_menu still supplies a valid active
        // identity exactly as older releases used it.
        let identities = match self.it.account_identities(client).await {
            Ok(identities) => identities,
            Err(error) => {
                tracing::warn!(%error, "could not discover alternate YouTube identities");
                Vec::new()
            }
        };
        self.it.set_visitor_data(previous_visitor_data);

        let chosen = persisted_id
            .as_deref()
            .and_then(|id| identities.iter().find(|identity| identity.data_sync_id == id));
        if let Some(identity) = chosen {
            if identities.len() == 1 {
                let selected = SelectedIdentity::from_identity(identity, active, false);
                self.persist_selected_identity(selected, active_visitor_data.as_deref())
                    .inspect_err(|_| {
                        self.restore_auth_transport(
                            previous_cookie.clone(),
                            previous_data_sync_id.clone(),
                        );
                        self.restore_session_cookie_setting(previous_cookie.as_deref());
                    })?;
                return Ok(SignInOutcome::Complete);
            }
            self.activate_identity(identity, identities.len() > 1, client).await.inspect_err(
                |_| {
                    self.restore_auth_transport(
                        previous_cookie.clone(),
                        previous_data_sync_id.clone(),
                    );
                    self.restore_session_cookie_setting(previous_cookie.as_deref());
                },
            )?;
            return Ok(SignInOutcome::Complete);
        }

        // A missing/unreadable list must not replace a previously selected channel with Google's
        // current default. Revalidate the stored server-issued id directly; account_menu either
        // confirms it and refreshes metadata, or the login fails closed.
        //
        // Only when the list is empty. A list that came back and does *not* contain the persisted
        // id means these cookies belong to a different Google account, so the stored id is theirs
        // to drop: forcing it here would delegate account A's channel onto account B's cookie and
        // fail every sign-in until the user signs out first.
        if identities.is_empty() {
            if let Some(data_sync_id) = persisted_id.as_deref() {
                let identity = persisted_identity
                    .as_ref()
                    .and_then(SelectedIdentity::as_account_identity)
                    .unwrap_or_else(|| AccountIdentity {
                        name: String::new(),
                        handle: None,
                        email: None,
                        thumbnail: None,
                        channel_id: None,
                        data_sync_id: data_sync_id.to_owned(),
                        page_id: None,
                        is_selected: false,
                    });
                self.activate_identity(
                    &identity,
                    persisted_identity.as_ref().is_some_and(|saved| saved.has_multiple_identities),
                    client,
                )
                .await
                .inspect_err(|_| {
                    self.restore_auth_transport(
                        previous_cookie.clone(),
                        previous_data_sync_id.clone(),
                    );
                    self.restore_session_cookie_setting(previous_cookie.as_deref());
                })?;
                return Ok(SignInOutcome::Complete);
            }
        }

        if identities.len() == 1 {
            // One channel stays seamless. Reuse the already-fetched active header instead of
            // introducing another network request or a new delegated id into the historical
            // single-account path.
            let mut selected = SelectedIdentity::from_account_info(active, false)
                .ok_or("That session didn't return an account identity")?;
            // That one channel can be a brand one, on a Google account with no channel of its
            // own. The active header carries no page id, so take it from the list row (#736).
            let only = &identities[0];
            if selected.data_sync_id.as_deref() == Some(only.data_sync_id.as_str()) {
                selected.page_id = only.page_id.clone();
            }
            // The active header can come without the address; the list names it for the account.
            selected.email = selected.email.or_else(|| only.email.clone());
            self.persist_selected_identity(selected, active_visitor_data.as_deref()).inspect_err(
                |_| {
                    self.restore_auth_transport(
                        previous_cookie.clone(),
                        previous_data_sync_id.clone(),
                    );
                    self.restore_session_cookie_setting(previous_cookie.as_deref());
                },
            )?;
            return Ok(SignInOutcome::Complete);
        }

        if identities.len() > 1 {
            // No persisted choice for these cookies: atomically keep the authenticated cookie,
            // mark the login unfinished, and remove stale projections. A restart will reopen the
            // required picker instead of silently acting as YouTube's default channel.
            self.it.set_data_sync_id(None);
            self.db.set_pending_auth_selection(&cookie, None).map_err(|error| {
                self.restore_auth_transport(previous_cookie.clone(), previous_data_sync_id.clone());
                self.restore_session_cookie_setting(previous_cookie.as_deref());
                error.to_string()
            })?;
            self.persist_visitor_data(active_visitor_data.as_deref());
            self.sync_active_account();
            let _ = self.app.emit("account-selection-required", ());
            return Ok(SignInOutcome::SelectionRequired);
        }

        // No selectable token was exposed (the normal historical single-channel response). Keep
        // the seamless path and persist the active header + response-context dataSyncId together.
        let selected = SelectedIdentity::from_account_info(active, false)
            .ok_or("That session didn't return an account identity")?;
        self.persist_selected_identity(selected, active_visitor_data.as_deref()).inspect_err(
            |_| {
                self.restore_auth_transport(previous_cookie.clone(), previous_data_sync_id.clone());
                self.restore_session_cookie_setting(previous_cookie.as_deref());
            },
        )?;
        Ok(SignInOutcome::Complete)
    }

    /// Fresh switcher rows for the account picker. Raw delegated ids never cross the Tauri
    /// boundary; the UI receives a process-local opaque selector and display metadata only.
    pub async fn account_identities(&self) -> Result<Vec<serde_json::Value>, String> {
        if !self.it.is_logged_in() {
            return Err("Sign in before switching channels.".into());
        }
        let client =
            self.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
        let identities = self.it.account_identities(client).await.map_err(|e| e.to_string())?;
        let selected_id = self.it.data_sync_id();
        // Nothing is selected yet during a forced first pick, so YouTube's own default marker
        // would be a lie: the user hasn't chosen it, and picking it is still a required step.
        let pending = auth_selection_pending(&self.db);
        Ok(identities
            .iter()
            .map(|identity| {
                let selected = !pending
                    && selected_id
                        .as_deref()
                        .map(|id| id == identity.data_sync_id)
                        .unwrap_or(identity.is_selected);
                identity_snapshot(identity, selected)
            })
            .collect())
    }

    /// Switch without a Google re-login. The selector is resolved against a fresh server list and
    /// account_menu must succeed under a one-off context for that exact identity before the shared
    /// transport, persistence, or UI is updated.
    pub async fn switch_account(&self, selection_key: &str) -> Result<serde_json::Value, String> {
        // Same as `sign_in`: this validates an identity it was handed, so let it hear the answer.
        innertube::without_healing(self.switch_account_inner(selection_key)).await
    }

    async fn switch_account_inner(&self, selection_key: &str) -> Result<serde_json::Value, String> {
        let _turn = self.auth.lock().await;
        if !self.it.is_logged_in() {
            return Err("Sign in before switching channels.".into());
        }
        let client =
            self.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
        let identities = self.it.account_identities(client).await.map_err(|e| e.to_string())?;
        let identity = identities
            .iter()
            .find(|identity| identity_selection_key(&identity.data_sync_id) == selection_key)
            .ok_or(
                "That YouTube channel is no longer available. Refresh the list and try again.",
            )?;
        self.activate_identity(identity, identities.len() > 1, client).await
    }

    async fn activate_identity(
        &self,
        identity: &AccountIdentity,
        has_multiple_identities: bool,
        client: &innertube::YouTubeClient,
    ) -> Result<serde_json::Value, String> {
        let refreshed =
            match self.it.account_menu_for_identity(client, &identity.data_sync_id).await {
                Ok(info) if info.name.is_some() => info,
                Ok(_) => {
                    return Err(
                        "YouTube did not confirm that channel. Try signing in again.".into()
                    );
                }
                Err(error) => {
                    return Err(format!("Couldn't switch YouTube channel: {error}"));
                }
            };
        let visitor_data = refreshed.visitor_data.clone();
        let selected =
            SelectedIdentity::from_identity(identity, refreshed, has_multiple_identities);
        self.persist_selected_identity(selected, visitor_data.as_deref())
    }

    /// Persist a freshly picked channel: the canonical selected identity, its projections, and the
    /// visitorData, then refresh the saved account row and the transport to match. context/15.
    fn persist_selected_identity(
        &self,
        selected: SelectedIdentity,
        visitor_data: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let account = selected.account_json(true);
        let selected_json = serde_json::to_string(&selected).map_err(|e| e.to_string())?;
        let account_json = account.to_string();
        let session_cookie = self
            .it
            .cookie()
            .ok_or("The YouTube session expired before the channel could be saved.")?;
        self.db
            .set_auth_identity(
                &session_cookie,
                &selected_json,
                selected.data_sync_id.as_deref(),
                &account_json,
            )
            .map_err(|e| format!("Couldn't save the selected YouTube channel: {e}"))?;
        self.persist_visitor_data(visitor_data);
        self.sync_active_account();
        self.forget_playlist_index();
        self.it.set_data_sync_id(selected.data_sync_id.clone());
        self.it.set_page_id(selected.data_sync_id.clone().zip(selected.page_id.clone()));
        self.clear_comments();
        let _ = self.app.emit("auth-changed", &account);
        Ok(account)
    }

    /// The playlist membership index belongs to one account, so a sign-out or a channel switch
    /// empties it. Its timestamp goes too, or the next sync would think it was still fresh.
    fn forget_playlist_index(&self) {
        self.db.clear_playlist_index();
        self.db.delete_setting(PLAYLIST_INDEX_STAMP);
        self.db.delete_setting(PLAYLIST_INDEX_READONLY);
    }

    fn restore_auth_transport(&self, cookie: Option<String>, data_sync_id: Option<String>) {
        self.it.set_cookie(cookie);
        self.it.set_data_sync_id(data_sync_id);
    }

    fn restore_session_cookie_setting(&self, cookie: Option<&str>) {
        if let Some(cookie) = cookie {
            self.db.set_setting("session_cookie", cookie);
        } else {
            self.db.delete_setting("session_cookie");
        }
    }

    fn persist_visitor_data(&self, visitor_data: Option<&str>) {
        if let Some(visitor_data) = visitor_data {
            self.it.set_visitor_data(Some(visitor_data.to_owned()));
            self.db.set_setting("visitor_data", visitor_data);
        }
    }

    /// Sign out: drop to guest. The saved row stays, so the account is still listed and one click
    /// from coming back. Deleting the credentials is `remove_google_account`, which the menu offers
    /// as its own action behind a confirm.
    pub async fn sign_out(&self) {
        let _turn = self.auth.lock().await;
        self.clear_session();
    }

    /// Saved Google accounts for the account menu. Display fields only: cookies, delegated ids and
    /// visitorData never cross the Tauri boundary (context/15).
    pub fn google_accounts(&self) -> Vec<serde_json::Value> {
        let active = self.db.get_setting("active_account");
        self.db
            .list_accounts()
            .into_iter()
            .map(|account| {
                let info = account
                    .account_json
                    .as_deref()
                    .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
                    .unwrap_or_else(|| serde_json::json!({}));
                serde_json::json!({
                    "id": account.id,
                    "name": info.get("name").cloned(),
                    "handle": info.get("handle").cloned(),
                    "email": info.get("email").cloned(),
                    "thumbnail": info.get("thumbnail").cloned(),
                    "active": active.as_deref() == Some(account.id.as_str()),
                })
            })
            .collect()
    }

    /// Activate a saved Google account without a webview round trip. The stored cookie is
    /// validated with `account_menu` first: Google rotates its short-lived tokens, and activating
    /// a dead session would leave the app half-logged-in. On success the transport, the
    /// projections and the UI all move together; on failure the previous session is left untouched.
    pub async fn switch_google_account(&self, id: &str) -> Result<serde_json::Value, String> {
        // The stored cookie being stale is the expected failure here, and the caller rolls back
        // on it. Waiting on a heal would only delay that by up to `HEAL_TIMEOUT`.
        innertube::without_healing(self.switch_google_account_inner(id)).await
    }

    async fn switch_google_account_inner(&self, id: &str) -> Result<serde_json::Value, String> {
        let _turn = self.auth.lock().await;
        let account = self.db.get_account(id).ok_or("That account is no longer saved.")?;
        let previous_cookie = self.it.cookie();
        let previous_data_sync_id = self.it.data_sync_id();
        let previous_visitor = self.it.visitor_data();

        self.it.set_cookie(Some(account.session_cookie.clone()));
        self.it.set_data_sync_id(account.data_sync_id.clone());
        self.it.set_visitor_data(account.visitor_data.clone());

        // An account saved mid multi-channel sign-in (cookie authenticated, no channel picked
        // yet) returns to the required picker instead of silently acting as YouTube's default.
        if account.selected_identity_json.is_none() {
            // Same rollback as the `account_menu` failure below: the transport already carries the
            // selected account, so returning without undoing it would leave the app requesting as
            // one account while the database and the UI still describe the other.
            if let Err(e) = self.db.set_pending_auth_selection(&account.session_cookie, Some(id)) {
                self.restore_auth_transport(previous_cookie, previous_data_sync_id);
                self.it.set_visitor_data(previous_visitor);
                return Err(format!("Couldn't activate the account: {e}"));
            }
            self.persist_visitor_data(account.visitor_data.as_deref());
            self.forget_playlist_index();
            let snapshot = self.account_snapshot();
            let _ = self.app.emit("account-selection-required", ());
            self.clear_comments();
            let _ = self.app.emit("auth-changed", &snapshot);
            return Ok(snapshot);
        }

        let client =
            self.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
        let outcome = match self.it.account_menu(client).await {
            Ok(info) if info.name.is_some() => Ok(info.visitor_data),
            Ok(_) => Err("That account's session has expired. Sign in with it again.".to_owned()),
            Err(error) => Err(format!("Couldn't switch accounts: {error}")),
        };
        let refreshed_visitor = match outcome {
            Ok(visitor_data) => visitor_data,
            Err(message) => {
                self.restore_auth_transport(previous_cookie, previous_data_sync_id);
                self.it.set_visitor_data(previous_visitor);
                return Err(message);
            }
        };

        self.db.restore_account(&account).map_err(|e| format!("Couldn't switch accounts: {e}"))?;
        // After the switch held, so a rolled-back one keeps the previous channel's page id.
        self.it.set_page_id(persisted_page_id(&self.db));
        // `account_menu` hands back a login-bound visitorData, and it may already have rotated the
        // jar out from under the row `restore_account` just wrote back. Re-sync both from what the
        // transport actually holds now.
        self.persist_visitor_data(refreshed_visitor.as_deref());
        self.sync_active_account();
        self.forget_playlist_index();
        let snapshot = self.account_snapshot();
        self.clear_comments();
        let _ = self.app.emit("auth-changed", &snapshot);
        Ok(snapshot)
    }

    /// Remove a saved Google account from the menu. Removing the active one signs out too.
    pub async fn remove_google_account(&self, id: &str) {
        let _turn = self.auth.lock().await;
        self.forget_account(id);
    }

    /// Delete a saved row, dropping to guest when it is the one driving requests. Active-ness
    /// comes from the live session cookie first, with `active_account` as the fallback for an
    /// already signed-out transport, so removing an account can never leave the transport holding
    /// its credentials.
    fn forget_account(&self, id: &str) {
        let live = self.it.cookie().and_then(|cookie| crate::db::account_key(&cookie));
        let active = live.as_deref() == Some(id)
            || self.db.get_setting("active_account").as_deref() == Some(id);
        self.db.remove_account(id);
        if active {
            self.clear_session();
        }
    }

    /// A sign-in, sign-out, account or channel switch, or a heal that re-minted the session: the
    /// comments' tokens belong to who was signed in before, so none of them may be used again.
    /// Called wherever `auth-changed` is emitted.
    fn clear_comments(&self) {
        self.comments.lock().unwrap().clear();
    }

    /// Drop the live session back to guest, leaving the saved rows alone.
    fn clear_session(&self) {
        self.it.set_cookie(None);
        self.it.set_data_sync_id(None);
        self.db.delete_setting("session_cookie");
        self.db.delete_setting("active_account");
        self.forget_playlist_index();
        let _ = self.db.clear_auth_identity();
        self.clear_comments();
        let _ = self.app.emit("auth-changed", serde_json::json!({ "signedIn": false }));
    }

    /// Mirror the live session + identity projections into the `accounts` table. Called at the end
    /// of every persist path (single-channel sign-in, channel pick, pending multi-channel sign-in,
    /// account switch), so the saved row for the active session is always current. Best-effort: a
    /// failure leaves the projections consistent with the transport and the next persist retries.
    fn sync_active_account(&self) {
        let Some(cookie) = self.it.cookie() else { return };
        let Some(id) = crate::db::account_key(&cookie) else { return };
        let account = StoredAccount {
            id,
            session_cookie: cookie.clone(),
            data_sync_id: self.db.get_setting("data_sync_id").filter(|id| !id.is_empty()),
            selected_identity_json: self.db.get_setting("selected_identity_json"),
            account_json: self.db.get_setting("account_json"),
            visitor_data: self.db.get_setting("visitor_data"),
            added_at: now_secs(),
        };
        if let Err(error) = self.db.upsert_account(&account) {
            tracing::warn!(%error, "could not persist the signed-in account row");
            return;
        }
        self.db.set_setting("active_account", &account.id);
        // The startup bootstrap reads this projection; keep it in step with the jar.
        self.db.set_setting("session_cookie", &cookie);
    }

    /// Write a jar the transport rotated (`cookie_changed`, #165 / KI-2) back where the next
    /// launch and the next account switch read it: the `session_cookie` projection and the
    /// account's own row. Keyed on the jar's own SAPISID, so a switch racing this write cannot
    /// file one account's cookies under another account's row.
    pub fn persist_rotated_cookie(&self) {
        let Some(cookie) = self.it.cookie() else { return };
        let Some(id) = crate::db::account_key(&cookie) else { return };
        self.db.set_setting("session_cookie", &cookie);
        self.db.update_account_cookie(&id, &cookie);
    }

    /// Keep-alive ping: rolls the session tokens and returns a fresh login-bound visitorData.
    /// The transport's own rotation only fires on requests the app makes, so an idle night leaves
    /// the jar to go stale, and `refresh_session` can only re-mint whichever account the login
    /// webview happens to hold. This is what keeps a switched-to account alive.
    ///
    /// Gated on the live cookie still being the active account, and re-checked after the await so
    /// a switch landing mid-request cannot be overwritten.
    pub async fn keep_session_alive(&self) {
        let Some(cookie) = self.it.cookie() else { return };
        let Some(active) = self.db.get_setting("active_account") else { return };
        if crate::db::account_key(&cookie).as_deref() != Some(active.as_str()) {
            return;
        }
        let Some(client) = self.clients.get(innertube::METADATA_CLIENT) else { return };
        let answer = self.it.account_menu(client).await;
        // A sign-in or a switch in progress saves the session itself.
        let Ok(_turn) = self.auth.try_lock() else { return };
        let live = self.it.cookie().and_then(|c| crate::db::account_key(&c));
        if live.as_deref() != Some(active.as_str())
            || self.db.get_setting("active_account").as_deref() != Some(active.as_str())
        {
            return;
        }
        match answer {
            Ok(info) if info.name.is_some() => {
                self.persist_visitor_data(info.visitor_data.as_deref());
                if let Some(id) = &info.google_id {
                    self.db.set_google_id(id);
                }
                self.sync_active_account();
                tracing::debug!("session keep-alive successful");
            }
            // A 200 without the account header, so the transport saw nothing wrong.
            Ok(_) => {
                tracing::warn!("session keep-alive: the session did not authenticate");
                self.it.reject_session();
            }
            Err(error) => tracing::warn!(%error, "session keep-alive failed"),
        }
    }

    /// Current account for the UI. New installs derive it from the canonical selected identity;
    /// legacy `account_json` remains a read fallback so existing databases migrate without a wipe.
    pub fn account_snapshot(&self) -> serde_json::Value {
        if auth_selection_pending(&self.db) && self.it.is_logged_in() {
            return serde_json::json!({
                "signedIn": true,
                "selectionRequired": true,
                "canSwitch": true,
            });
        }
        if let Some(selected) = selected_identity_from_db(&self.db) {
            return selected.account_json(self.it.is_logged_in());
        }
        let mut v = self
            .db
            .get_setting("account_json")
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({}));
        v["signedIn"] = serde_json::json!(self.it.is_logged_in());
        v
    }

    /// `is_upload` comes off the queue row, never off `/player`: the response that has to be
    /// handled here (LOGIN_REQUIRED) carries no `videoDetails` to read it from. Issue #71.
    pub async fn resolve(
        &self,
        video_id: &str,
        is_upload: bool,
        duration_secs: i64,
    ) -> Result<PlaybackData, ResolveError> {
        // A local file is its own "stream": no network, no cache, no extraction (local.rs).
        if let Some(path) = crate::local::song_path(video_id) {
            return crate::local::playback_data(video_id, path).map_err(|_| {
                // Gone since the last scan. Forget it here rather than at the next scan, and say
                // so — the UI drops the row (and any Shortcuts tile) on the spot instead of
                // leaving something that can only fail again.
                let removed = crate::local::forget_missing(&self.db, path);
                let _ = self.app.emit("local-changed", serde_json::json!({ "removed": removed }));
                ResolveError::LocalMissing(path.to_owned())
            });
        }
        // Callers asking for the same id at once take turns, and every turn after the first finds
        // the first one's URL in the cache just below instead of asking YouTube again.
        let turn = resolve_turn(&self.resolving, video_id);
        let _turn = turn.lock().await;
        // Latency cache first (context/11) — honor expiry, never a source of truth.
        //
        // The URL has to outlive the *track*, not just the load. googlevideo keeps serving a
        // response it already started past `expire`, so a stale URL plays happily from the top;
        // but every seek past the demuxer cache is a *new* request, and that one gets a 403. A
        // flat 60s margin is plenty for a three-minute song and useless for an hour-long mix,
        // which is why seeking in long videos died while short ones were fine. Issue #188.
        // The cost of asking for more life than a row has is one resolve.
        let now = now_secs();
        if let Some(c) = self.db.get_stream(video_id, cache_horizon(now, duration_secs)) {
            tracing::debug!(video_id, "stream url cache hit");
            // Cached URL carries no fresh metadata; the UI already has it from the queue item.
            //
            // The URL was validated under one client's User-Agent, so the replay sends the same
            // one. An empty map (what this used to return) sent the audio proxy upstream as
            // reqwest's default, and left mpv on the previous track's UA. `is_upload` is false by
            // construction: upload URLs are never cached (see the write below).
            let headers = match c.client.as_deref() {
                Some(k) => self.orchestrator.headers_for(k, false),
                None => Default::default(),
            };
            return Ok(PlaybackData {
                video_id: video_id.to_owned(),
                stream_url: c.url,
                itag: c.itag,
                headers,
                expires_in_seconds: c.expires_at - now,
                loudness_db: c.loudness_db,
                // Cached alongside the URL: a hit skips `/player`, so without it a replay never
                // registered in watch history — and neither did a first listen whose stream the
                // gapless lookahead had already cached (issue #83). `None` on rows written before
                // the column, on a row whose ping an earlier play already sent (#764), and on
                // whatever YouTube declines a stale `ei` for; the ping is best-effort either way.
                playback_ping: c.ping_url.zip(c.ping_client).map(|(url, client)| PlaybackPing {
                    url,
                    client,
                    watchtime_url: c.watchtime_url,
                }),
                title: None,
                // Cached too: it repairs a queue row that came without an artist (#779).
                artists: c.artists,
                duration: None,
                thumbnail: None,
                // Cached alongside the URL: a hit skips `/player`, so without it a replay inside
                // the cache window (hours, and every track you just listened to) would fall back
                // to the queue row's flag, which is exactly the thing that can't be trusted.
                is_video: c.is_video,
                is_episode: c.is_episode,
                subtitles: None, // read from the row where they are wanted, `Self::subtitles`
                live: false,     // never written to the cache, see below
                stream_client: c.client.unwrap_or_else(|| "cache".to_owned()),
            });
        }
        let data = self
            .orchestrator
            .resolve(video_id, is_upload, self.quality(), &self.disabled_clients())
            .await?;
        // Never cache rustypipe URLs: googlevideo serves them only for bounded-Range requests,
        // which mpv doesn't send → LOADING_FAILED(-13). Caching one poisons the videoId for ~6h.
        //
        // Nor upload URLs: they expire in minutes (32 seconds without the MLPT context), and the
        // read above only accepts a row with 60s of life left, so the write is dead on arrival.
        //
        // Nor a live playlist (#424): the broadcast it describes can end and the recording take
        // its videoId within the cache window, and a replay then needs a real `/player` answer.
        if data.stream_client != "rustypipe" && !is_upload && !data.live {
            self.db.put_stream(
                video_id,
                &crate::db::CachedStream {
                    url: data.stream_url.clone(),
                    itag: data.itag,
                    expires_at: now + data.expires_in_seconds.max(0),
                    loudness_db: data.loudness_db,
                    is_video: data.is_video,
                    is_episode: data.is_episode,
                    ping_url: data.playback_ping.as_ref().map(|p| p.url.clone()),
                    ping_client: data.playback_ping.as_ref().map(|p| p.client.clone()),
                    watchtime_url: data
                        .playback_ping
                        .as_ref()
                        .and_then(|p| p.watchtime_url.clone()),
                    client: Some(data.stream_client.clone()),
                    artists: data.artists.clone(),
                    subtitles: (data.subtitles.as_ref())
                        .and_then(|s| serde_json::to_string(s).ok()),
                },
                now,
            );
            if data.subtitles.is_some() {
                // Its lyrics may be on screen already, looked for while nobody knew of these: a
                // queue brought back paused is not resolved until it is played.
                self.db.forget_missed_lyrics(video_id);
                let _ = self.app.emit("lyrics-updated", video_id);
            }
        }
        Ok(data)
    }

    /// The subtitles YouTube listed for `video_id` when it was resolved for playing, once a resolve
    /// under way is through. Never a request: without one there are none.
    pub async fn subtitles(&self, video_id: &str) -> Option<innertube::Subtitles> {
        let turn = resolve_turn(&self.resolving, video_id);
        let _turn = turn.lock().await;
        self.db.get_subtitles(video_id, now_secs())
    }

    /// Start a fresh queue from one track (a search-result click), then hydrate the radio via
    /// `next` (skipped when autoplay is off) and prime the gapless lookahead.
    pub async fn play_song(self: &std::sync::Arc<Self>, seed: SongItem) {
        if self.link_route(|_| {
            let track = song_to_track(&seed);
            crate::listentogether::shareable(&track).then_some(RemoteAction::PlayTrack { track })
        }) {
            return;
        }
        if self.lt.is_guest().await {
            // Guests follow the host; clicking a song adds it to the shared queue instead
            // (Spotify-Jam-style). The host client auto-approves and stamps who added it.
            self.lt.suggest(song_to_track(&seed)).await;
            return;
        }
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let video_id = seed.video_id.clone();
        let sticky = self.sticky_shuffle();

        // A local file isn't a videoId YouTube has ever heard of: it has no radio, and asking for
        // one offline (where local music earns its keep) is a guaranteed-failing request.
        // Autoplay off means the song plays and the queue ends there (#238): the radio hydrated
        // below is exactly the "recommended tracks" that setting turns off.
        let no_radio = crate::local::is_local_song(&video_id) || !self.autoplay_enabled();
        let position = self.current_position();

        {
            let mut q = self.queue.lock().await;
            // Unplayed manual adds survive a context switch (Spotify semantics): they follow the
            // new track, ahead of its radio (hydration appends behind them).
            let mut carried = upcoming_queued(&q.items, q.current);
            // Both of these read what `keep_context` is about to take, so they go before it.
            let shuffled = q.shuffle_orig.is_some();
            q.keep_context(position);
            // No radio behind it, so don't promise one in the header.
            q.source_name = (!no_radio).then(|| format!("{} Radio", seed.title));
            q.items = vec![seed];
            q.items.append(&mut carried);
            q.epoch += 1;
            q.current = 0;
            q.lookahead_loaded = None;
            q.radio_seed = None; // single-song queue → autoplay re-seeds from the last track
            q.source_id = None;
            q.radio = false;
            // Hold off the autoplay early trigger `start_current` is about to spawn: this queue is
            // one track long, so it would fetch the very radio being hydrated below (#255).
            q.hydrating = (!no_radio).then_some(gen);
            // Shuffle carries into the new queue only when it's sticky (re-snapshotted after
            // radio hydration); otherwise a new context starts unshuffled.
            q.shuffle_orig = (sticky && shuffled).then(|| q.items.clone());
        }

        if !self.start_current(gen).await {
            self.end_hydration(gen).await;
            return;
        }

        if no_radio {
            self.prime_lookahead(gen).await;
            return;
        }

        // Hydrate up-next radio (context/08) — non-fatal if it fails. Seed the radio playlist
        // directly (`RDAMVM<videoId>`): a bare next(videoId) returns only the seed song + an
        // automixPreviewVideoRenderer, so the queue would never grow past one track.
        let radio_id = format!("RDAMVM{video_id}");
        let hydrated = self
            .it
            .next(
                self.clients.get(innertube::METADATA_CLIENT).unwrap(),
                Some(&video_id),
                Some(&radio_id),
            )
            .await;
        self.end_hydration(gen).await; // autoplay may top this queue up from here on
        match hydrated {
            Ok(mut next) => {
                self.freshen_radio(&mut next.items);
                let mut q = self.queue.lock().await;
                if self.generation.load(Ordering::SeqCst) != gen {
                    return; // superseded
                }
                // Deduped against the queue, not just against the seed: a carried manual add can
                // be in the radio page too, and it should stay where the user put it.
                let mut seen: HashSet<String> =
                    q.items.iter().map(|i| i.video_id.clone()).collect();
                let had_album = q.knows_album();
                for item in next.items {
                    if seen.insert(item.video_id.clone()) {
                        q.items.push(item);
                    } else if let Some(have) =
                        q.items.iter_mut().find(|i| i.video_id == item.video_id)
                    {
                        // Search and home cards carry no album name; the radio's own row for the
                        // same track does (#309). Nor its video twin, signed in (#442), nor the
                        // "Save to library" toggle: a search row comes from an anonymous request
                        // and has no account to carry one for (#680).
                        adopt_twin(have, &item);
                        adopt_details(have, &item);
                        have.library = have.library.take().or(item.library);
                    }
                }
                if !had_album {
                    self.announce_album(&q);
                }
                // Shuffle on → the radio hydration is part of the queue: snapshot it as the
                // "original" order, then shuffle the upcoming tracks. (Runs before the lookahead
                // is primed, so nothing stale is in mpv.)
                if q.shuffle_orig.is_some() {
                    q.shuffle_orig = Some(q.items.clone());
                    let cur = q.current;
                    shuffle_upcoming(&mut q.items, cur, self.shuffle_whole_queue());
                }
                drop(q);
                self.emit_queue().await;
                // `start_current` already sent the room this track with a queue of one: the radio
                // only exists from here, and guests would see nothing after it until it ends.
                self.lt_broadcast_queue().await;
            }
            Err(e) => tracing::warn!(error = %e, "next() radio hydration failed"),
        }

        self.prime_lookahead(gen).await;
    }

    /// Play a finite list of tracks (a playlist/album). `start` is the clicked track; `None`
    /// means "just play the playlist" (the header Play button) — first track, or any track when
    /// shuffle is on. Unlike `play_song` this seeds NO radio — the given items *are* the queue
    /// (context/08: playlist playback). `source_id` (the page's playlist/album playlist id) makes
    /// autoplay continue with that context's radio when the queue runs out. `source_name` is the
    /// page title for the queue panel's "Next from" header; `shuffle` (the page Shuffle buttons)
    /// turns shuffle ON for this queue — the backend owns the randomization, so un-shuffle can
    /// restore the true order and every re-shuffle is fresh.
    ///
    /// `rest` is what the playlist page had not loaded, if anything: the queue is seeded from the
    /// tracks it had and the rest is walked in the background ([`Self::fill_playlist`]) so a long
    /// playlist starts playing now instead of after ~50 chained round trips. A shuffle with no
    /// `start` opens on a song from anywhere in the list all the same ([`Self::opener`]).
    ///
    /// `dynamic` is an explicit pick from the page shuffle menu, which implies shuffle either way:
    /// `Some(true)` dynamic, `Some(false)` plain. `None` leaves it to sticky shuffle.
    #[allow(clippy::too_many_arguments)]
    pub async fn play_tracks(
        self: &std::sync::Arc<Self>,
        items: Vec<SongItem>,
        start: Option<usize>,
        source_id: Option<String>,
        source_name: Option<String>,
        shuffle: bool,
        rest: Option<Rest>,
        dynamic: Option<bool>,
    ) {
        let shuffle = shuffle || dynamic.is_some();
        if items.is_empty() {
            return;
        }
        if self.link_route(|_| {
            let (tracks, start) = remote_list(&items, start);
            (!tracks.is_empty()).then(|| RemoteAction::PlayTracks {
                tracks,
                start,
                source_id: source_id.clone(),
                source_name: source_name.clone(),
                shuffle,
            })
        }) {
            return;
        }
        if self.lt.is_guest().await {
            self.emit_guest_hint();
            return;
        }
        // A mix has no "rest of the playlist" worth walking (see `is_mix`) — drop the token.
        let rest = rest.filter(|_| !is_mix(source_id.as_deref()));
        let sticky = self.sticky_shuffle();
        // Explicitly requested by a page Shuffle button, or already on and set to stick across
        // queues (issue #117: off by default, so an album opened while shuffle is on plays in
        // order).
        let (before, keep_shuffled) = {
            let mut q = self.queue.lock().await;
            q.asked += 1;
            ((q.epoch, q.asked), shuffle || (sticky && q.shuffle_orig.is_some()))
        };
        let opener = match &rest {
            Some(rest) if keep_shuffled && start.is_none() => {
                let song = self.opener(rest).await;
                if self.lt.is_guest().await {
                    return; // joined a room while it was fetched
                }
                let q = self.queue.lock().await;
                if (q.epoch, q.asked) != before {
                    return; // something else was played, or asked for, while it was fetched
                }
                drop(q);
                song
            }
            _ => None,
        };
        let position = self.current_position();
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch = {
            let mut q = self.queue.lock().await;
            // Asked for, or sticking under the same rule as shuffle. Checked against the new
            // queue below: it needs a radio to draw on.
            let keep_dynamic = dynamic.unwrap_or(sticky && q.dynamic);
            let start = match start {
                Some(i) => i.min(items.len() - 1),
                None if keep_shuffled => {
                    rand::Rng::gen_range(&mut rand::thread_rng(), 0..items.len())
                }
                None => 0,
            };
            // Unplayed manual adds survive a context switch (Spotify semantics) — spliced back in
            // right after the new current track, ahead of the new context.
            let carried = upcoming_queued(&q.items, q.current);
            // After `keep_shuffled` and `carried`, both of which read what this takes.
            q.keep_context(position);
            q.items = items;
            q.epoch += 1;
            q.current = start;
            q.lookahead_loaded = None;
            q.source_id = source_id.clone();
            q.radio_seed = radio_seed_for(source_id);
            q.source_name = source_name;
            q.radio = false; // a chosen playlist/album; `start_radio` sets it back on for its own
            q.hydrating = None; // a `play_song` radio still in flight is for a queue that's gone
            q.opened_on = opener.as_ref().map(|song| song.video_id.clone());
            if keep_shuffled {
                // Snapshot the real playlist order (for un-shuffle), then play the clicked track
                // first with everything else shuffled behind it. Carried adds are spliced in
                // after — un-shuffle drops them, same as adds made while shuffled (snapshot
                // semantics, see toggle_shuffle).
                q.shuffle_orig = Some(q.items.clone());
                let start = q.current;
                q.current = shuffle_new_queue(&mut q.items, start);
                // Not in the snapshot: its own page brings it there (`opened_on`).
                if let Some(song) = opener {
                    q.items.insert(0, song);
                }
            } else {
                q.shuffle_orig = None; // non-sticky shuffle ends with the queue it was turned on for
            }
            // The suggestions themselves come from `start_current`'s top-up below.
            q.dynamic = keep_shuffled && keep_dynamic && q.dynamic_allowed();
            // Carried adds keep their meaning in the new queue: Play next right after the clicked
            // track, Add to queue behind the new playlist (#369).
            let (next, added): (Vec<_>, Vec<_>) = carried.into_iter().partition(|i| i.queued);
            let at = q.current + 1;
            q.items.splice(at..at, next);
            let mix = keep_shuffled && !added.is_empty() && self.shuffle_whole_queue();
            q.items.extend(added);
            if mix {
                let cur = q.current;
                shuffle_upcoming(&mut q.items, cur, true);
            }
            q.epoch
        };
        // start_current emits now-playing + queue + persists; prime the gapless lookahead after.
        // Not before a shuffle has the whole list: the primed track stays next, so it would always
        // be one of the first songs. The walk primes when it is done.
        let mixing = keep_shuffled && rest.is_some();
        if self.start_current(gen).await && !mixing {
            self.prime_lookahead(gen).await;
        }
        if let Some(rest) = rest {
            let me = self.clone();
            let fill = if mixing { Fill::Shuffled } else { Fill::Playing };
            tokio::spawn(async move { me.fill_playlist(epoch, gen, rest, fill).await });
        }
    }

    /// A song from anywhere in the list `rest` belongs to, for a shuffle to open on. `None` when the
    /// pick is one of the songs already here, and when YouTube does not say in time.
    async fn opener(&self, rest: &Rest) -> Option<SongItem> {
        let client = self.clients.get(innertube::METADATA_CLIENT)?;
        let at = rand::Rng::gen_range(&mut rand::thread_rng(), 0..rest.total.max(1));
        let ask = self.it.playlist_song_at(client, &rest.token, at as u64);
        tokio::time::timeout(OPENER_WAIT, ask).await.ok()?.ok()?
    }

    /// Start a radio (context/08): an endless YouTube-generated queue seeded on a song, artist,
    /// album or playlist. `kind` is one of `song` / `artist` / `album` / `playlist` and `id` the
    /// matching videoId or browseId; `name` is what the queue header calls it.
    ///
    /// A radio *is* a playlist id — the whole feature is a prefix convention plus one `/next`
    /// call. Songs and playlists build theirs client-side (`RDAMVM…` / `RDAMPL…`); artists can't,
    /// so theirs comes off the artist page (`radio_playlist_id`). Once started it continues
    /// through the same autoplay path as any other queue ([`Self::extend_queue_radio`]), which is
    /// why this only has to install a first page and a seed.
    ///
    /// `start` is where a song's radio begins, and asks for that very version of it: a time in a
    /// music video, or lyrics synced to one, fit nothing else.
    pub async fn start_radio(
        self: &std::sync::Arc<Self>,
        kind: &str,
        id: &str,
        name: Option<String>,
        start: Option<f64>,
    ) -> Result<(), String> {
        if self.lt.is_guest().await {
            self.emit_guest_hint();
            return Ok(());
        }
        // Guarded here rather than in each menu: everything without a YouTube item behind it
        // (files on disk, the locally-built On Repeat) would otherwise reach `/next` as an id
        // YouTube has never heard of.
        if crate::local::is_local_song(id)
            || id.starts_with(crate::local::ALBUM_PREFIX)
            || id.starts_with(crate::local::ARTIST_PREFIX)
            || id == ON_REPEAT_ID
            || is_local_playlist(id)
        {
            return Err("This has no radio behind it.".into());
        }
        let client = self.clients.get(innertube::METADATA_CLIENT).ok_or("no metadata client")?;
        // Resolve the seed to (videoId?, radio playlist id). Album and artist need a page fetch:
        // an album's radio keys off its audio playlist, not its `MPRE…` browseId, and an artist
        // radio id is server-supplied.
        let (video_id, playlist_id) = match kind {
            "song" => (Some(id.to_owned()), format!("RDAMVM{id}")),
            "playlist" => (None, radio_seed_for(Some(id.to_owned())).unwrap()),
            "album" => {
                let page = self.it.album(client, id).await.map_err(|e| e.to_string())?;
                let pl = page.playlist_id.ok_or("This album has no radio.")?;
                (None, radio_seed_for(Some(pl)).unwrap())
            }
            "artist" => {
                let page = self.it.artist(client, id).await.map_err(|e| e.to_string())?;
                match page.radio_playlist_id {
                    Some(pl) => (None, pl),
                    // No radio button on the header: fall back to a radio on this artist's most
                    // played track, which is roughly what that button seeds anyway.
                    None => {
                        let top = page.top_songs.first().ok_or("This artist has no radio.")?;
                        (Some(top.video_id.clone()), format!("RDAMVM{}", top.video_id))
                    }
                }
            }
            other => return Err(format!("unknown radio kind: {other}")),
        };

        let (mut items, seed) = self.fetch_radio(video_id.as_deref(), &playlist_id).await?;
        // The seed song comes back inside the first page (usually first, but the panel decides):
        // start there so a radio on song X actually opens on X. Only what follows it is reordered,
        // and a radio with no seed song (artist, album, playlist) is reordered whole.
        let start = start.filter(|s| kind == "song" && s.is_finite() && *s >= 0.0);
        let seed_at = video_id.as_ref().and_then(|v| seed_row(&mut items, v, start.is_some()));
        self.freshen_radio(&mut items[seed_at.map_or(0, |i| i + 1)..]);
        let title = name.map(|n| format!("{n} Radio"));

        // Radio on the song that's already playing: splice instead of replacing, so the track
        // keeps playing without a re-buffer (Metrolist's `startRadioSeamlessly`).
        let playing_seed = {
            let q = self.queue.lock().await;
            video_id.is_some() && q.items.get(q.current).map(|i| &i.video_id) == video_id.as_ref()
        };
        if playing_seed && !self.player.is_idle() {
            self.splice_radio(items, seed, title).await;
            if let Some(pos) = start {
                self.user_seek(pos).await?;
            }
            return Ok(());
        }
        // Handed to `loadfile` as `start=` (see `start_current`); mpv drops a seek sent before the
        // file is loaded. Keyed on the seed's id, so it can't land on a different track.
        // `latest_position` is left alone on purpose: `play_tracks` below reads it as the position
        // the replaced queue is resumed at (`keep_context`), and that is not the link's offset.
        if let (Some(pos), Some(vid), Some(_)) = (start, video_id.as_ref(), seed_at) {
            *self.pending_seek.lock().unwrap() = Some((vid.clone(), pos));
        }
        self.play_tracks(items, Some(seed_at.unwrap_or(0)), Some(seed), title, false, None, None)
            .await;
        self.queue.lock().await.radio = true;
        Ok(())
    }

    /// Fetch a radio's first page, escalating when YouTube hands back a dead one. Returns the
    /// tracks plus the playlist id that actually produced them (autoplay's seed, which is not
    /// necessarily the one asked for).
    ///
    /// A `RDAMVM…` radio for an obscure or region-locked track routinely answers with the seed
    /// song and nothing else, and "start radio" then looks like it did nothing. So: ask the song
    /// what mix it belongs to (`automixPreviewVideoRenderer`) and take that instead.
    ///
    /// ponytail: two rungs, not Metrolist's three — the third scrapes the Related tab, which needs
    /// a whole endpoint + an ATV-only filter to salvage the cases these two already miss. Add it
    /// if songs turn up that reach here and still come back empty.
    async fn fetch_radio(
        &self,
        video_id: Option<&str>,
        playlist_id: &str,
    ) -> Result<(Vec<SongItem>, String), String> {
        const NO_RADIO: &str = "YouTube has no radio for this.";
        let client = self.clients.get(innertube::METADATA_CLIENT).ok_or("no metadata client")?;
        let first =
            self.it.next(client, video_id, Some(playlist_id)).await.map_err(|e| e.to_string())?;
        if first.items.len() > 1 {
            return Ok((first.items, playlist_id.to_owned()));
        }
        let Some(video_id) = video_id else { return Err(NO_RADIO.into()) };
        let bare = self.it.next(client, Some(video_id), None).await.map_err(|e| e.to_string())?;
        if let Some(mix) = bare.automix_playlist_id {
            let page = self
                .it
                .next(client, Some(video_id), Some(&mix))
                .await
                .map_err(|e| e.to_string())?;
            if page.items.len() > 1 {
                return Ok((page.items, mix));
            }
        }
        if bare.items.len() > 1 {
            return Ok((bare.items, format!("RDAMVM{video_id}")));
        }
        Err(NO_RADIO.into())
    }

    /// Install a radio behind the track that's already playing: history and the current song stay,
    /// everything after them becomes the radio. Manual "add to queue" items are carried rather
    /// than destroyed (same rule as a context switch in `play_tracks`) — Metrolist silently drops
    /// them, which on a desktop app is just losing the user's work.
    async fn splice_radio(
        self: &std::sync::Arc<Self>,
        items: Vec<SongItem>,
        seed: String,
        title: Option<String>,
    ) {
        {
            let mut q = self.queue.lock().await;
            if !self.sticky_shuffle() {
                q.shuffle_orig = None; // a radio is a new context, so a non-sticky shuffle ends here
            }
            splice_radio_into(&mut q, items, seed, title);
            // Whatever mpv had primed as the gapless next belongs to the old queue.
            if q.lookahead_loaded.take().is_some() {
                let _ = self.player.clear_playlist();
            }
        }
        self.emit_queue().await;
        self.persist_queue().await;
        self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        self.lt_broadcast_queue().await;
    }

    /// Walk the rest of a playlist in the background and append it to the playing queue, page by
    /// page. The alternative (what the UI used to do) is loading every page *before* starting
    /// playback: continuation tokens are chained, so that's ~50 sequential round trips on a
    /// 5000-track playlist, all of them before the first note.
    ///
    /// Shuffle stays a real shuffle: the pages are mixed through the *unplayed* tail
    /// ([`append_page`]), all at once when the last is in, so the list on screen changes order once.
    /// Several are asked for together ([`InnerTube::playlist_pages`]) to get there sooner.
    ///
    /// Guarded by `epoch` ([`QueueState::epoch`]): if the user starts something else mid-walk, the
    /// pages are dropped rather than appended to a queue they don't belong to. Skipping around
    /// inside this queue doesn't stop it. `gen` is the load the walk started under, only for
    /// priming. [`Fill`] says which queue the pages join.
    async fn fill_playlist(
        self: &std::sync::Arc<Self>,
        epoch: u64,
        gen: u64,
        rest: Rest,
        fill: Fill,
    ) {
        // ponytail: ~5k tracks at 100/page. A bound so a playlist that keeps handing out tokens
        // can't walk forever; raise it if a real playlist ever hits the cap.
        const MAX_PAGES: usize = 50;
        let Some(client) = self.clients.get(innertube::METADATA_CLIENT) else { return };
        let mut token = rest.token;
        let shuffled = matches!(fill, Fill::Shuffled);
        // The page after this one alone, unless there is a hurry.
        let total = if shuffled { rest.total } else { 0 };
        let mut held = Vec::new();
        let mut pages = 0;
        // The first page goes out at once so the panel visibly starts filling; after that the
        // walk emits at most once a second. Every page is a *full* payload (the rows changed),
        // and a 50-page walk of a 5,000-track playlist sends ~67 MB of JSON through
        // `webview.eval` if each one is announced. The final state is emitted after the loop.
        let mut last_emit: Option<std::time::Instant> = None;
        for _ in 0..MAX_PAGES {
            let page = match self.it.playlist_pages(client, &token, total).await {
                Ok(page) => page,
                // A page that fails ends the walk — better a short queue than a stalled one.
                Err(e) => {
                    tracing::warn!(error = %e, "playlist fill stopped early");
                    break;
                }
            };
            if page.items.is_empty() {
                break; // an empty page is the end, token or not
            }
            let mut items = page.items;
            // The rest of an added playlist belongs to the same block: same markers, same heading,
            // and its order left alone (shuffle is about the playlist that's playing).
            if let Fill::Queued(from) = &fill {
                for item in &mut items {
                    item.queued_end = true;
                    item.queued_from = from.clone();
                }
            }
            if shuffled {
                held.extend(items);
                if self.queue.lock().await.epoch != epoch {
                    return;
                }
                match page.continuation {
                    Some(next) if held.len() < MAX_PAGES * 100 => token = next,
                    _ => break,
                }
                continue;
            }
            if !self.take_page(epoch, items, matches!(fill, Fill::Playing)).await {
                return;
            }
            pages += 1;
            if last_emit.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)) {
                last_emit = Some(std::time::Instant::now());
                self.emit_queue().await;
            }
            // Only while nothing has been skipped since the walk began. A skip loads its own track
            // and primes behind it; priming while that load is still resolving hands mpv a next
            // entry for a playlist `loadfile` is about to replace.
            // ponytail: after a skip the walk stops re-priming, so a page that lands behind a
            // current track that was the last one gets no gapless handoff (the track-end fallback
            // loads it instead). Re-prime once the skip's load has settled if that gap matters.
            if self.generation.load(Ordering::SeqCst) == gen {
                self.prime_lookahead(gen).await;
            }
            match page.continuation {
                Some(next) => token = next,
                None => break,
            }
        }
        if !held.is_empty() {
            if !self.take_page(epoch, held, true).await {
                return;
            }
            pages += 1;
        }
        // `play_tracks` left it to the walk, which may have come back with nothing.
        if shuffled && self.generation.load(Ordering::SeqCst) == gen {
            self.prime_lookahead(gen).await;
        }
        // Persist/broadcast once at the end, not per page: the queue JSON grows with every page and
        // nothing else reads it mid-walk.
        if pages > 0 {
            tracing::info!(pages, "playlist fill appended pages");
            self.emit_queue().await; // whatever the throttle above held back
            self.persist_queue().await;
            self.lt_broadcast_queue().await;
        }
    }

    /// Songs a playlist walk brought, into the queue they are for. False when another queue owns the
    /// state by now: it is left alone, and there is nothing to persist.
    async fn take_page(&self, epoch: u64, items: Vec<SongItem>, playing: bool) -> bool {
        let mut q = self.queue.lock().await;
        if q.epoch != epoch {
            return false;
        }
        let before = q.items.get(q.current + 1).map(|i| i.video_id.clone());
        let whole = self.shuffle_whole_queue();
        append_page(&mut q, items, playing, whole);
        // An append can retarget a primed repeat-all wrap (index 0 → the new tail), and a page
        // landing in front of the tail adds can take the primed slot; drop the lookahead when it
        // stops pointing at what plays next, same check as `insert_queued`. `append_page` leaves a
        // still-valid slot alone, so the common case re-primes to a no-op instead of re-resolving
        // on every page.
        let expected = next_index(q.items.len(), q.current, q.repeat);
        let after = q.items.get(q.current + 1).map(|i| i.video_id.clone());
        if q.lookahead_loaded.is_some() && (q.lookahead_loaded != expected || before != after) {
            q.lookahead_loaded = None;
            let _ = self.player.clear_playlist();
        }
        true
    }

    /// Explicit play/pause intent, as opposed to a bare toggle.
    pub async fn play(self: &std::sync::Arc<Self>) {
        self.set_transport(TransportIntent::Play, false).await;
    }

    pub async fn pause(self: &std::sync::Arc<Self>) {
        self.set_transport(TransportIntent::Pause, false).await;
    }

    /// Play/pause toggle that also starts a *restored* (or exhausted) queue: if mpv has nothing
    /// loaded but the queue is non-empty, load the current track (applying any resume position);
    /// otherwise just toggle mpv. Keeps the UI's single play/pause button working after a restart.
    pub async fn resume_or_toggle(self: &std::sync::Arc<Self>) {
        self.set_transport(TransportIntent::Toggle, false).await;
    }

    async fn set_transport(
        self: &std::sync::Arc<Self>,
        intent: TransportIntent,
        from_remote: bool,
    ) {
        if !from_remote {
            let mut target_playing = false;
            if self.link_route(|v| {
                target_playing = match intent {
                    TransportIntent::Play => true,
                    TransportIntent::Pause => false,
                    TransportIntent::Toggle => !v.playing,
                };
                Some(if target_playing { RemoteAction::Play } else { RemoteAction::Pause })
            }) {
                // Shown at once; the other device's answer follows within a round trip.
                let _ = self
                    .app
                    .emit("playback-state", if target_playing { "playing" } else { "paused" });
                return;
            }
        }
        let is_playing = self.is_playing.load(Ordering::Relaxed);
        let (is_guest, guest_control) = self.lt.guest_transport_state().await;
        let decision = decide_transport(intent, is_playing, is_guest, guest_control);
        match decision {
            TransportDecision::GuestRemote { play } => {
                // Guest playback is host-driven: the host's app runs it if the room allows (#603).
                let action = if play { RemoteAction::Play } else { RemoteAction::Pause };
                if self.lt.guest_control(action).await {
                    // Shown at once; the host's broadcast moves this player within a round trip.
                    // If it never comes (the host dropped off), the real state goes back up.
                    let _ =
                        self.app.emit("playback-state", if play { "playing" } else { "paused" });
                    let me = self.clone();
                    crate::rt::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(1500)).await;
                        let actual = me.is_playing.load(Ordering::Relaxed);
                        me.emit_own("playback-state", if actual { "playing" } else { "paused" });
                        if from_remote && actual != play {
                            me.link_republish_play_state(actual);
                        }
                    });
                    return;
                }
                self.snap_refused_transport(is_playing, from_remote);
            }
            TransportDecision::GuestBlocked => {
                self.snap_refused_transport(is_playing, from_remote);
            }
            TransportDecision::Noop => {
                if is_guest && from_remote {
                    self.link_republish_play_state(is_playing);
                }
            }
            TransportDecision::LocalPause => {
                let _ = self.player.pause();
            }
            TransportDecision::LocalPlay | TransportDecision::LocalToggle => {
                if self.player.is_idle() {
                    let (idx, has_items) = {
                        let q = self.queue.lock().await;
                        (q.current, !q.items.is_empty())
                    };
                    if has_items {
                        self.play_index(idx).await;
                        return;
                    }
                }
                let _ = if decision == TransportDecision::LocalPlay {
                    self.player.play()
                } else {
                    self.player.toggle()
                };
            }
        }
    }

    /// Snap linked remotes and the OS media widget back to our real state after refusing a guest
    /// play/pause request (#988).
    fn snap_refused_transport(&self, is_playing: bool, from_remote: bool) {
        if from_remote {
            self.link_republish_play_state(is_playing);
        }
        if let Some(m) = &self.media {
            m.set_playback(is_playing, self.current_position(), self.player.speed());
        }
    }

    /// Republish our real play/pause state on the Device Link while we are the link player, so a
    /// linked remote clears its optimistic button state immediately when a command is refused.
    fn link_republish_play_state(&self, playing: bool) {
        if !self.link.linked() {
            return;
        }
        let pos_ms = (self.current_position() * 1000.0) as i64;
        let p = if playing {
            let mut p = Playback::at(PlaybackKind::Play, pos_ms);
            p.playing = true;
            p
        } else {
            Playback::at(PlaybackKind::Pause, pos_ms)
        };
        let _ = self.link.publish(p);
    }

    /// Jump to a specific queue index.
    pub async fn play_index(self: &std::sync::Arc<Self>, index: usize) {
        self.play_index_at(index, None).await;
    }

    /// [`Self::play_index`], opening the track `start` seconds in (a comment's timecode). Goes
    /// through `pending_seek` like every other start offset: mpv drops a seek sent before the file
    /// is loaded, so it can't be issued after this returns.
    pub async fn play_index_at(self: &std::sync::Arc<Self>, index: usize, start: Option<f64>) {
        // ponytail: the remote's PlayIndex carries no start, so a timecode on a linked phone plays
        // from the top. Add `start` to the action if that ever matters.
        if self.link_route(|v| {
            remote_row(v, index).map(|(index, id)| RemoteAction::PlayIndex { index, id })
        }) {
            return;
        }
        if self.lt.is_guest().await {
            if let Some((index, id)) = self.lt_wire_row(index).await {
                if self.lt.guest_control(RemoteAction::PlayIndex { index, id }).await {
                    return;
                }
            }
            self.emit_guest_hint(); // guest playback is host-driven
            return;
        }
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let video_id = {
            let mut q = self.queue.lock().await;
            if index >= q.items.len() {
                return;
            }
            q.seek_to(index);
            q.lookahead_loaded = None;
            q.items[index].video_id.clone()
        };
        if let Some(pos) = start.filter(|s| s.is_finite() && *s > 0.0) {
            *self.pending_seek.lock().unwrap() = Some((video_id.clone(), pos));
        }
        // The next mpv tick is seconds away because the track must be resolved first. Until then
        // `latest_position` is still the value that pause/exit persistence will write, so seed it
        // from `pending_seek` when that saved position belongs to this exact video. A different
        // track must start at zero instead of inheriting the restored track's position.
        let resume = self
            .pending_seek
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(pending_id, _)| pending_id == &video_id)
            .map_or(0.0, |(_, position)| *position);
        self.latest_position.store(resume.to_bits(), Ordering::SeqCst);
        if self.start_current(gen).await {
            self.prime_lookahead(gen).await;
        }
    }

    /// The Song/Video switch (#442): play the current track's other version, from where it is. The
    /// row trades its id for its `counterpart` and keeps the old one there, so the switch goes back
    /// the same way. The reload is the failed-track retry's (`on_track_failed`).
    pub async fn switch_version(self: &std::sync::Arc<Self>) {
        if self.lt.is_guest().await {
            self.emit_guest_hint();
            return;
        }
        {
            let mut q = self.queue.lock().await;
            let cur = q.current;
            let pos = self.current_position();
            // `q.duration` doubles as the proof mpv is on this file, as in `on_track_failed`.
            let resume = q.duration > 0.0 && pos > 1.0 && pos < q.duration;
            let Some(item) = q.items.get_mut(cur) else { return };
            let old = item.video_id.clone();
            let pos = twin_position(pos, &item.counterpart_segments);
            if !swap_version(item) {
                return;
            }
            // A video's cut runs its own length; `backfill_metadata` reads it off `/player`.
            item.duration = None;
            if resume {
                *self.pending_seek.lock().unwrap() = Some((item.video_id.clone(), pos));
            }
            // Un-shuffling rebuilds the queue from this copy, which would bring the old one back.
            if let Some(orig) = q.shuffle_orig.as_mut() {
                if let Some(o) = orig.iter_mut().find(|i| i.video_id == old) {
                    swap_version(o);
                }
            }
            q.lookahead_loaded = None;
        }
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if self.start_current(gen).await {
            self.prime_lookahead(gen).await;
        }
    }

    /// Make the queue's row `index` the song it is of, when YouTube's own playlist put a music video
    /// there (discussion 848): those lists hold the video wherever a song has one, intro and all.
    /// Only while videos are not asked for ([`wants_video`]), and one row at a time as it comes up to
    /// play, because each is a search. The video stays as the row's other version, so the Song/Video
    /// switch goes back to it, and a row that already has one is left as it is.
    async fn song_over_video(&self, index: usize) {
        if wants_video(&self.db) || self.lt.is_guest().await {
            return;
        }
        let gen = self.generation.load(Ordering::SeqCst);
        let (video, epoch, starting) = {
            let q = self.queue.lock().await;
            let Some(row) = q.items.get(index) else { return };
            // A queue of one comes round to the row that plays: never under the listener's ears.
            let starting = index == q.current;
            if starting && !self.current_loading() {
                return;
            }
            if !is_mix(q.source_id.as_deref()) || !lists_a_video(row) {
                return;
            }
            (row.clone(), q.epoch, starting)
        };
        // Half heard as the video before a restart: the saved position is the video's.
        if self.pending_seek.lock().unwrap().as_ref().is_some_and(|(id, _)| *id == video.video_id) {
            return;
        }
        // The song waits for this. Past the limit the video plays, as it always did.
        let song = crate::import::song_of(self, &video);
        let Ok(Some(song)) = tokio::time::timeout(Duration::from_secs(2), song).await else {
            return;
        };
        {
            let mut q = self.queue.lock().await;
            let q = &mut *q;
            if q.epoch != epoch || q.lookahead_loaded == Some(index) {
                return; // another queue, or the player holds the video already
            }
            // Its turn came while this was asked. The start that plays it asks for itself, and may
            // have loaded the video by now.
            let superseded = !starting || self.generation.load(Ordering::SeqCst) != gen;
            if index == q.current && superseded {
                return;
            }
            let is_it = |i: &SongItem| i.video_id == video.video_id;
            let Some(row) = q.items.get_mut(index).filter(|i| is_it(i)) else { return };
            take_song(row, &song);
            // Un-shuffling rebuilds the queue from this copy, which would bring the video back. The
            // same video can be there twice, once queued by hand: this row's own copy first.
            if let Some(orig) = q.shuffle_orig.as_mut() {
                let own = orig.iter().position(|i| *i == video);
                if let Some(at) = own.or_else(|| orig.iter().position(is_it)) {
                    take_song(&mut orig[at], &song);
                }
            }
        }
        self.emit_queue().await;
        self.persist_queue().await;
        self.lt_broadcast_queue().await;
    }

    /// [`Self::song_over_video`] for the row after `next`, before karaoke prepares it.
    async fn settle_after(&self, next: usize) {
        let after = {
            let q = self.queue.lock().await;
            next_index(q.items.len(), next, q.repeat)
        };
        if let Some(after) = after {
            self.song_over_video(after).await;
        }
    }

    /// The song a queued music video is the other version of (#767): its id, and the segments that
    /// take a moment of the song to the video (`twin_position`). `None` for anything but a video
    /// YouTube pairs with a song.
    pub async fn video_twin(&self, video_id: &str) -> Option<(String, Vec<innertube::Segment>)> {
        let q = self.queue.lock().await;
        let mut row = q.items.iter().find(|i| i.video_id == video_id && i.is_video)?.clone();
        swap_version(&mut row).then(|| (row.video_id, row.counterpart_segments))
    }

    /// The music video settings changed: move the queue's rows onto the version they now pick, so
    /// the next song follows the switch, not the setting its album was opened under (#464). The
    /// playing row is left alone, it has its own Song/Video switch. Also run when a playlist's
    /// twins arrive (#542). True when a row moved, the queue then emitted and persisted.
    pub async fn apply_version_preference(self: &std::sync::Arc<Self>) -> bool {
        if self.lt.is_guest().await {
            return false;
        }
        let video = wants_video(&self.db);
        let stale_lookahead = {
            let mut q = self.queue.lock().await;
            let q = &mut *q;
            let cur = q.current;
            let primed_id = |q: &QueueState| {
                q.lookahead_loaded.and_then(|i| q.items.get(i)).map(|i| i.video_id.clone())
            };
            let primed = primed_id(q);
            let playing = q.items.get(cur).map(|i| i.video_id.clone());
            let mut changed = false;
            for (i, item) in q.items.iter_mut().enumerate() {
                changed |= i != cur && prefer_version(item, video);
            }
            // Un-shuffling rebuilds the queue from this copy, which would bring the old ones back.
            for item in q.shuffle_orig.iter_mut().flatten() {
                changed |= Some(&item.video_id) != playing.as_ref() && prefer_version(item, video);
            }
            if !changed {
                return false;
            }
            // mpv holds the old version as the gapless next.
            let stale = primed.is_some() && primed != primed_id(q);
            if stale {
                q.lookahead_loaded = None;
                let _ = self.player.clear_playlist();
            }
            stale
        };
        self.emit_queue().await;
        self.persist_queue().await;
        if stale_lookahead {
            self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        }
        self.lt_broadcast_queue().await;
        true
    }

    /// Advance the queue after a track ended (EOF) or died (load error). Don't assume mpv
    /// gaplessly transitioned — ask it: if a lookahead was primed mpv is already playing the
    /// next entry (just sync pointer + UI); if mpv went idle (lookahead absent/failed, or the
    /// track errored on a single-entry playlist) load the next track explicitly, otherwise
    /// playback silently stalls while the UI shows a phantom "now playing".
    pub async fn on_track_ended(self: &std::sync::Arc<Self>) {
        if self.lt.is_guest().await {
            return; // the host drives track changes for guests; don't auto-advance locally
        }
        let (has_next, primed, sleep) = {
            let mut q = self.queue.lock().await;
            // The file that ended is the one the queue left: advancing would skip the track being
            // loaded, which `start_current` starts when it is ready. mpv has nothing after the old
            // file (`start_current` cleared it), so it sits idle until then.
            if self.current_loading() {
                tracing::info!("track ended while the next one loads, waiting for it");
                return;
            }
            let primed = next_index(q.items.len(), q.current, q.repeat)
                .is_some_and(|next| q.lookahead_loaded == Some(next));
            // Nothing is primed while the timer waits for the end, so a primed next track means
            // mpv was already fading into it when the timer was set: the timer is that track's.
            let sleep = !primed && self.take_sleep_at_track_end();
            match next_index(q.items.len(), q.current, q.repeat) {
                Some(next) => {
                    q.seek_to(next);
                    (true, primed, sleep)
                }
                None => (false, false, sleep),
            }
        };
        if sleep {
            // The sleep timer's "end of track": nothing was primed, so mpv is idle now. The queue
            // points at the next track, which Play loads (`resume_or_toggle` on an idle player).
            tracing::info!("sleep timer: stopped at the end of the track");
            {
                let mut q = self.queue.lock().await;
                // The ended track's. The next one's are its row's until it loads.
                q.duration = 0.0;
                q.live = false;
                let _ = self.player.set_loop_file(self.loops_file(q.repeat));
            }
            // The next track starts from its beginning, now or after a restart.
            self.latest_position.store(0f64.to_bits(), Ordering::SeqCst);
            self.flush_position();
            if let Some(item) = self.current_item().await {
                self.announce_waiting(&item, false);
            }
            self.lt_on_play_state(false).await;
            self.emit_queue().await;
            self.persist_queue().await;
            self.emit_sleep_timer();
            return;
        }
        if !has_next {
            // Try autoplay before declaring the queue dead (the early trigger usually already
            // extended it; this is the fallback when that didn't land in time). Off the pump:
            // spawn, and let the task either continue playback or do the pause bookkeeping —
            // pausing here and un-pausing a second later would flicker every consumer (UI,
            // MPRIS, Discord).
            let me = self.clone();
            crate::rt::spawn(async move {
                let gen = me.generation.fetch_add(1, Ordering::SeqCst) + 1;
                if me.extend_queue_radio(gen).await > 0 {
                    {
                        let mut q = me.queue.lock().await;
                        let next = q.current + 1; // the first appended track
                        q.seek_to(next);
                        q.lookahead_loaded = None; // start_current's loadfile replaces mpv's playlist
                    }
                    if me.start_current(gen).await {
                        me.prime_lookahead(gen).await;
                    }
                } else {
                    tracing::info!("queue exhausted");
                    me.emit_own("playback-state", "paused");
                    // mpv goes idle without flipping its pause flag, so no Paused event will fire
                    // — tell the OS widget + Discord ourselves or they show "playing" forever
                    // past the last song.
                    me.media_set_playing(false);
                    // Same for a Listen Together room: running out isn't a pause press, so no
                    // `Paused` event says it either.
                    me.lt_on_play_state(false).await;
                }
            });
            return;
        }
        if !primed || self.player.is_idle() {
            // No gapless handoff happened. `is_idle` alone is not enough: right at EOF mpv can
            // still report not-idle before it settles, and with nothing primed that would send us
            // into the gapless branch below — a phantom "now playing" over a silent player. If we
            // never primed this index, mpv cannot have advanced into it; load explicitly. Bump the
            // generation so any in-flight lookahead resolve discards itself (double-enqueue).
            let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            tracing::info!("no primed lookahead at track end — loading next explicitly");
            // start_current's loadfile *replaces* mpv's playlist, so whatever was recorded here is
            // gone either way — clear it like every other load path (play_index, on_track_failed,
            // play_tracks) does. Left stale, the re-prime below can no-op as "already primed"
            // against an entry mpv no longer holds, and the next track end finds nothing to
            // advance into.
            self.queue.lock().await.lookahead_loaded = None;
            if self.start_current(gen).await {
                self.prime_lookahead(gen).await;
            }
            return;
        }
        // mpv already advanced into the primed lookahead. Sync pointer + UI, prime the next.
        let gen = self.generation.load(Ordering::SeqCst);
        {
            let mut q = self.queue.lock().await;
            // `af` is global in mpv and the appended entry couldn't carry its own, so the new track
            // is playing at the *previous* one's gain until this lands.
            if let Some(loudness) = q.lookahead_loudness_db.take() {
                q.current_loudness_db = loudness;
                if let Err(e) = self.player.set_gain(self.track_gain(loudness)) {
                    tracing::warn!(error = %e, "applying lookahead loudness gain failed");
                }
            }
            // The primed entry is what's playing now — nothing is primed beyond it. (Also what
            // lets a single-item repeat-all queue re-prime itself instead of "already primed".)
            q.lookahead_loaded = None;
            q.karaoke_cur = q.karaoke_next.take();
            q.karaoke_next = q.karaoke_next2.take();
            q.karaoke_next2 = None;
            q.current_is_karaoke = q.lookahead_is_karaoke;
            q.current_karaoke_model = q.lookahead_karaoke_model.take();
            // What was queued next is playing now: move its cache pin with it.
            if let Some(engine) = self.karaoke_engine() {
                engine.promote_next_pin();
            }
            q.lookahead_is_karaoke = false;
            q.lookahead_karaoke_model = None;
            self.karaoke_push_wants(&q);
            q.current_client = q.lookahead_client.take();
            // New track is now playing → fresh history state (mirrors start_current).
            q.playback_ping = q.lookahead_playback_ping.take();
            self.new_play(&mut q);
            q.duration = 0.0;
            q.live = false;
        }
        if let Some(item) = self.current_item().await {
            self.emit_now_playing(&item, "gapless", false);
            // Same as `start_current`: an autoplay-appended track carries no rating of its own.
            self.refresh_from_next(&item.video_id, gen);
        }
        self.emit_queue().await;
        self.persist_queue().await; // index advanced without an explicit load → persist it
                                    // Listen Together host: announce the gapless advance to the room.
        self.lt_broadcast_current_track(0, true).await;
        tracing::info!("advanced to next track (gapless)");
        // Its instrumental may already be playable, made while the last song played.
        let me = self.clone();
        crate::rt::spawn(async move { me.karaoke_check_current_stream().await });
        // Prime off the pump, not on it. `prime_lookahead` resolves the next stream over the
        // network, and this fn is awaited by the mpv event pump — blocking here stops mpv's events
        // being drained for the length of a round-trip, which delays the new track's `duration`
        // (its progress bar) and, worse, the *next* track-end. The generation guard inside already
        // makes a superseded resolve discard itself, so it's safe to detach.
        let me = self.clone();
        crate::rt::spawn(async move {
            me.prime_lookahead(gen).await;
            me.extend_queue_radio(gen).await; // autoplay early trigger (no-op unless tail is near)
            me.top_up_suggestions().await; // dynamic shuffle (no-op unless running low)
        });
    }

    /// Which client's URL the playing track was resolved from ("WEB_REMIX", "VISIONOS", ...).
    /// Names the culprit in a playback-error toast, which on Windows is the only diagnostic a
    /// reporter can actually produce.
    pub async fn current_stream_client(&self) -> Option<String> {
        self.queue.lock().await.current_client.clone()
    }

    /// A track died at the player layer (dead/403 URL). If WEB_REMIX served it, record the failure
    /// so the next resolve for this id bypasses WEB_REMIX (context/06 §2). Then retry the SAME
    /// track once — the re-resolve now runs the direct-URL fallback clients, which is what makes
    /// PoToken-enforced/niche videos playable — before giving up and advancing the queue.
    /// Returns true when the track was retried (so the caller can skip the error toast).
    pub async fn on_track_failed(self: &std::sync::Arc<Self>) -> bool {
        let seen = self.generation.load(Ordering::SeqCst);
        // The file that failed is the one the user moved off, not the track the queue points at
        // and `start_current` is still loading: nothing to evict, mark or retry, and no toast.
        if self.current_loading() {
            tracing::info!("track failed while the next one loads, ignored");
            return true;
        }
        let (video_id, client, already_retried) = {
            let q = self.queue.lock().await;
            let vid = q.items.get(q.current).map(|i| i.video_id.clone());
            let retried = vid.is_some() && vid == q.retried;
            (vid, q.current_client.clone(), retried)
        };
        if let (Some(vid), Some(c)) = (video_id, client) {
            // Whatever served it, the URL is dead — evict so the retry can't replay it from cache.
            self.db.evict_stream(&vid);
            if c == MAIN_CLIENT {
                tracing::warn!(video_id = %vid, "WEB_REMIX stream failed on GET — marking + evicting");
                self.orchestrator.mark_web_remix_failed(&vid).await;
            }
            // Retry once, whatever served it. This used to be WEB_REMIX and cache only, on the
            // reasoning that a fallback client had already had its turn. That holds for a URL
            // that was dead on arrival and not for one that dies an hour in: a direct client's
            // URL can go bad mid-track (expiry, a seek's fresh request refused), and skipping
            // straight to the next song is the "long mixes just drop" report. Issue #188.
            // The `retried` marker is cleared on every queue pointer move, so this is once per
            // play of a track, not once ever.
            if !already_retried && self.lt.is_guest().await {
                // A guest's queue is the host's, so `start_current` is the wrong tool: on a failed
                // resolve it skips ahead to a track the room isn't playing. Reload from the room
                // instead. mpv went idle with the dead file, which is what makes the re-sync reload
                // (fresh URL, the cached one was evicted above) at the live position.
                self.queue.lock().await.retried = Some(vid.clone());
                tracing::info!(video_id = %vid, "guest track failed, reloading from the room");
                self.lt.request_sync().await;
                return true;
            }
            if !already_retried {
                self.queue.lock().await.retried = Some(vid.clone());
                tracing::info!(video_id = %vid, "retrying failed track via fallback clients");
                self.reload_current(&vid, seen).await;
                return true;
            }
        }
        self.on_track_ended().await;
        false
    }

    /// Load the playing track again, where it is. The caller evicted its cached URL first, so the
    /// resolve asks YouTube for a fresh one. Not for a Listen Together guest, whose queue is the
    /// host's (see the callers). `seen` is the generation the caller looked at: a skip since then
    /// owns playback, and its load and offset are not this reload's to replace.
    async fn reload_current(self: &std::sync::Arc<Self>, vid: &str, seen: u64) {
        let gen = seen + 1;
        if self.generation.compare_exchange(seen, gen, Ordering::SeqCst, Ordering::SeqCst).is_err()
        {
            return;
        }
        {
            let mut q = self.queue.lock().await;
            // start_current's loadfile replaces mpv's playlist
            q.lookahead_loaded = None;
            // Come back where the user was, not at 0. `q.duration` is mpv's own, reset to 0 on
            // every load, so it is also the proof that mpv really was playing *this* file: on a
            // gapless advance `latest_position` still holds the previous track's until the next
            // tick. `start_current` consumes this.
            let pos = self.current_position();
            if q.duration > 0.0 && pos > 1.0 && pos < q.duration {
                *self.pending_seek.lock().unwrap() = Some((vid.to_owned(), pos));
            }
        }
        if self.start_current(gen).await {
            self.prime_lookahead(gen).await;
        }
    }

    /// The playing stream keeps running dry mid-song: it downloads slower than it plays (#956).
    /// Nothing fails, so `on_track_failed` never runs, and the cached URL brings the same slow link
    /// back after a restart. Drop it and play on from a fresh one. If that one starves too, the
    /// second reload skips WEB_REMIX for this song (context/06 §2). Then stop: a link that slow on
    /// every client is the network, and asking YouTube again would only spend the user's IP.
    pub async fn on_starving(self: &std::sync::Arc<Self>, path: &str) {
        let seen = self.generation.load(Ordering::SeqCst);
        // Only a YouTube stream has another link to try: not a local file, a karaoke instrumental
        // still being written, or an RSS podcast's own host. And only the file playing now: a
        // report that arrives after a skip is about the track before. Not once the user paused
        // either, since the reload ends in `play()`.
        if self.current_loading()
            || !(crate::audioproxy::is_stream(path) || crate::orchestrator::is_youtube_stream(path))
            || self.player.path().as_deref() != Some(path)
            || self.player.is_paused()
        {
            return;
        }
        let (vid, client, reloads) = {
            let mut q = self.queue.lock().await;
            let Some(vid) = q.items.get(q.current).map(|i| i.video_id.clone()) else { return };
            // A broadcast's next segment is not late because of its link.
            if q.live {
                return;
            }
            let Some(reloads) = q.starve_reload(&vid) else {
                tracing::info!(video_id = %vid, "stream still running dry, out of fresh links for this play");
                return;
            };
            (vid, q.current_client.clone(), reloads)
        };
        tracing::warn!(video_id = %vid, client = ?client, reloads, "stream keeps running dry, reloading from a fresh link");
        self.db.evict_stream(&vid);
        if reloads > 1 && client.as_deref() == Some(MAIN_CLIENT) {
            self.orchestrator.mark_web_remix_failed(&vid).await;
        }
        if self.lt.is_guest().await {
            // The re-sync reloads only a player with nothing loaded, at the room's position.
            let _ = self.player.stop();
            self.lt.request_sync().await;
            return;
        }
        self.reload_current(&vid, seen).await;
    }

    /// The audio device went away under a loaded file (a PC waking from sleep re-enumerates its
    /// devices, or one was unplugged). mpv ends the file with an error exactly like a dead URL
    /// does, and routing it through `on_track_failed` is what made a sleeping PC wake up playing
    /// music by itself: the retry evicted a perfectly good stream URL, `start_current` ends with an
    /// unconditional `play()` so the user's pause was thrown away, the device was still missing so
    /// the next track failed the same way, and the app walked the queue (scrobbling each track it
    /// touched) until the device came back and one of those `play()` calls stuck. Issue #267.
    ///
    /// Nothing is wrong with the stream, so stay exactly where we are. mpv is idle now, so the
    /// remembered position is what `resume_or_toggle` reloads at when the user presses play.
    pub async fn on_audio_device_lost(&self) {
        let pos = self.current_position();
        // Read the position first: this empties mpv's playlist, which resets `time-pos`.
        //
        // The file died, the *playlist* didn't. mpv runs with no `keep-open` and with
        // `prefetch-playlist`, so it moves straight on to the appended gapless lookahead and
        // tries it too. If the device came back in between (a PipeWire restart, a Bluetooth
        // blip) that track starts playing, unpaused, while the queue still points at this one:
        // the same "woke up playing music by itself" the retry path used to cause.
        let _ = self.player.stop();
        let mut q = self.queue.lock().await;
        q.lookahead_loaded = None;
        if let Some(item) = q.items.get(q.current) {
            if q.duration > 0.0 && pos > 1.0 && pos < q.duration {
                *self.pending_seek.lock().unwrap() = Some((item.video_id.clone(), pos));
            }
        }
    }

    /// The crossfade lookahead's track failed to open. The current track is unaffected, so the queue
    /// and transport stay put; clearing `lookahead_loaded` makes `on_track_ended` load the next
    /// track explicitly, and evicting its URL stops the cache serving it again (for hours) to fail
    /// in front of the user.
    pub async fn on_lookahead_failed(&self) {
        let video_id = {
            let mut q = self.queue.lock().await;
            let idx = q.lookahead_loaded.take();
            idx.and_then(|i| q.items.get(i)).map(|item| item.video_id.clone())
        };
        let Some(video_id) = video_id else { return };
        tracing::warn!(video_id = %video_id, "lookahead stream died, evicting its cached URL");
        self.db.evict_stream(&video_id);
    }

    /// Whether a `start_current` for the current generation is still resolving or loading
    /// ([`Self::loading`]).
    fn current_loading(&self) -> bool {
        loading_current(self.loading.load(Ordering::SeqCst), self.generation.load(Ordering::SeqCst))
    }

    /// Resolve + load the current track into mpv (replace). Returns false if resolve failed or the
    /// request was superseded.
    async fn start_current(self: &std::sync::Arc<Self>, gen: u64) -> bool {
        if self.generation.load(Ordering::SeqCst) != gen {
            return false; // user moved on
        }
        let pending = LoadInFlight::new(&self.loading, gen);
        // The old track's next is not the new one's. Dropped now rather than at the load, so that
        // if the old track ends during the resolve mpv goes idle instead of starting it, and with
        // crossfade on no fade into it begins (`playlist-clear` keeps the playing file and
        // `drop_preload(false)` leaves a fade already running alone). The load replaces the
        // playlist anyway.
        let _ = self.player.clear_playlist();
        // Resolve the current track, auto-skipping any that no client can play (dead / region-locked
        // videos — context/06 "no client could resolve") instead of stalling the queue on them.
        // Bounded: each failure advances current by one, so the loop terminates at the queue tail.
        let (mut item, data) = loop {
            let current = self.queue.lock().await.current;
            self.song_over_video(current).await;
            if self.generation.load(Ordering::SeqCst) != gen {
                return false; // user moved on
            }
            let Some(item) = self.current_item().await else { return false };
            let resolved = self
                .resolve(
                    &item.video_id,
                    item.is_upload,
                    parse_duration_ms(item.duration.as_deref()) / 1000,
                )
                .await;
            // A resolve takes seconds; a skip during it bumps the generation. Re-check before
            // acting on the result: an abandoned failure would otherwise move `current` under the
            // track that's already playing and leave a stale error banner (nothing clears it, the
            // new track's now-playing fired before the banner appeared).
            if self.generation.load(Ordering::SeqCst) != gen {
                return false;
            }
            match resolved {
                Ok(d) => break (item, d),
                // A deleted local file is gone for good, so it leaves the queue outright rather
                // than being skipped over — a row that can only ever fail again is noise. Every
                // other failure is transient in principle (network, region, a cipher self-heal),
                // so those keep their place.
                Err(ResolveError::LocalMissing(_)) => {
                    let exhausted = {
                        let mut q = self.queue.lock().await;
                        let cur = q.current;
                        if cur < q.items.len() {
                            q.remove_row(cur);
                        }
                        q.lookahead_loaded = None;
                        // `current` now points at what followed it. When it was the tail, step
                        // back onto the last surviving track: an index past the end leaves the
                        // transport pointing at nothing, and Play does nothing at all.
                        let exhausted = q.current >= q.items.len();
                        if exhausted {
                            let last = q.items.len().saturating_sub(1);
                            q.seek_to(last);
                        }
                        exhausted
                    };
                    self.emit_queue().await;
                    self.persist_queue().await;
                    self.lt_broadcast_queue().await;
                    self.emit_notice(&format!("{} is no longer on your disk", item.title));
                    if exhausted {
                        return false;
                    }
                }
                Err(e) if e.affects_every_track() => {
                    // Nothing is wrong with this track: the network is down, or YouTube is
                    // refusing every anonymous client right now. Skipping would walk the whole
                    // queue in a couple of seconds, toast once per track and persist the new
                    // position, so stay exactly where we are and say what happened.
                    self.emit_error(&item.video_id, &e.to_string());
                    return false;
                }
                Err(e) => {
                    let mut q = self.queue.lock().await;
                    // Deliberately ignores repeat-all: wrapping the unplayable-skip would spin
                    // forever on a queue where nothing resolves. Skips stop at the tail.
                    if q.current + 1 >= q.items.len() {
                        drop(q);
                        self.emit_error(&item.video_id, &e.to_string()); // nothing left to skip to
                        return false;
                    }
                    let next = q.current + 1;
                    q.seek_to(next);
                    q.lookahead_loaded = None;
                    drop(q);
                    self.emit_skip(&item.title, skip_reason(&e));
                    self.emit_queue().await;
                }
            }
        };
        // Held across the load, as `enqueue_lookahead` holds it for its enqueue and record.
        let load_guard = self.reload_mutex.lock().await;
        if self.generation.load(Ordering::SeqCst) != gen {
            return false; // user moved on
        }
        // Resume a restored position, but only for the exact track it was saved against (any first
        // play consumes it, so jumping elsewhere doesn't inherit it). This is handed to `loadfile`
        // as `start=`, not issued as a seek afterwards: mpv does *not* queue a seek that arrives
        // before the file is loaded. It fails with MPV_ERROR_COMMAND and playback starts at 0, so
        // a restored position and a failed-track retry both lost their offset (issue #188).
        let seek = self
            .pending_seek
            .lock()
            .unwrap()
            .take()
            .filter(|(vid, _)| *vid == item.video_id)
            .map(|(_, pos)| pos);
        let stream_url = mpv_stream_url(&data);
        let dur_secs = parse_duration_ms(item.duration.as_deref()) / 1000;
        let req = karaoke_prepare_request(
            &item.video_id,
            stream_url.clone(),
            &data.stream_url,
            &data.headers,
            dur_secs,
        );
        let play_u = self.play_url(PinSlot::Current, &item.video_id, &stream_url);
        let is_karaoke = play_u != stream_url;
        // `load` replaces mpv's playlist: nothing is queued next any more. A marker left behind
        // the old track must not outlive the playlist this load wipes, hence the guard (the one
        // `enqueue_lookahead` records under) and `loaded` right after it.
        self.unpin_karaoke(PinSlot::Next);
        if let Some(engine) = self.karaoke_engine() {
            engine.set_playing_stream(None);
        }
        // Every change of track lands here, so this is where one fades in over the track playing
        // (#488). Not a starving track reloaded where it is (`on_starving`): faded in over itself,
        // the song plays twice, a second apart. Matched in place: a `player::Error` held in a
        // binding makes this future !Send.
        let gain = self.track_gain(data.loudness_db);
        let (in_place, again) = {
            let q = self.queue.lock().await;
            let starved = q.starved.as_ref().is_some_and(|(id, _)| *id == item.video_id);
            (
                seek.is_some() && starved,
                // Skipped to itself (a queue of one), or played again from a list.
                q.karaoke_cur.as_ref().is_some_and(|r| r.video_id == item.video_id),
            )
        };
        // The reload is the same play: a pause pressed while its link resolved stays a pause. So
        // does the sleep timer's, on whatever was on its way.
        let slept = self.slept.load(Ordering::SeqCst) == gen;
        let resume = !((in_place || slept) && self.player.is_paused());
        let faded = match if in_place || again || !fades_picked(&self.db) {
            self.player.load(&play_u, &data.headers, gain, seek, data.live).map(|()| false)
        } else {
            self.player.load_fading(&play_u, &data.headers, gain, seek, data.live)
        } {
            Ok(faded) => faded,
            Err(e) => {
                self.emit_error(&item.video_id, &e.to_string());
                return false;
            }
        };
        self.queue.lock().await.loaded(req);
        drop(pending);
        drop(load_guard);
        // Where mpv starts, from now on: its first tick comes after the unpause, and that pause
        // flag's Play (`lt_on_play_state`) reads this. Left at the last track's position, a Continue
        // here told the device link the music was back where this desktop last stopped, and the
        // phone picked it up there later.
        self.latest_position.store(seek.unwrap_or(0.0).to_bits(), Ordering::SeqCst);
        // Listen Together host: announce the track before `play`, whose pause-flag change is the
        // room's Play. Sent after, a skip while paused reaches guests as "play" on the old track
        // first. At the position mpv starts at, so a retry or a restored context isn't sent as 0.
        self.lt_broadcast_current_track((seek.unwrap_or(0.0) * 1000.0) as i64, resume).await;
        // The broadcast waits on the room: a clear or another track may have come in meanwhile.
        if self.generation.load(Ordering::SeqCst) != gen {
            return false;
        }
        if resume {
            let _ = self.player.play();
        }
        // Items played from cards/radio can arrive without a duration; the player response knows
        // the exact length of the cut we stream. Backfill before emitting — lyrics matching keys
        // on it (a wrong-cut LRCLIB match plays lyrics seconds off the audio).
        backfill_metadata(
            &mut item,
            data.duration.as_deref(),
            data.artists.as_deref(),
            data.is_video,
            data.is_episode,
            data.thumbnail.as_deref(),
        );
        // A broadcast's picture is segment bases too (#424), so there is no 720p file to pair.
        self.attach_video(&item.video_id, item.is_video && !data.live, &play_u);
        {
            let mut q = self.queue.lock().await;
            if self.generation.load(Ordering::SeqCst) != gen {
                return false; // cleared or replaced while this waited for the lock
            }
            q.current_client = Some(data.stream_client.clone());
            q.current_loudness_db = data.loudness_db;
            let engine_model = self.karaoke_engine().map(|e| e.model());
            q.current_is_karaoke = is_karaoke;
            q.current_karaoke_model = if is_karaoke { engine_model } else { None };
            self.karaoke_push_wants(&q);
            if !is_karaoke && self.karaoke_active() {
                // Skipped to a track being prepared ahead: its stream may be far enough along.
                let me = self.clone();
                crate::rt::spawn(async move { me.karaoke_check_current_stream().await });
            }
            // Fresh play → fresh history state (context/01 §registerPlayback). A starving track's
            // reload is the same play: no second listen, history ping or watch-time session.
            q.playback_ping = data.playback_ping.clone();
            if !in_place {
                self.new_play(&mut q);
            }
            // A fade sends the new track's length when it starts, which can be before this, and
            // mpv reports a duration only when it changes: zeroed here, it would stay 0 all song.
            if !faded {
                q.duration = 0.0;
            }
            // Across a restart too: the restored track is announced before anything resolves it,
            // and a broadcast restored as an ordinary track came back with a seek bar (#424).
            if q.live || data.live {
                let id = if data.live { item.video_id.as_str() } else { "" };
                self.db.set_setting("live_video", id);
            }
            q.live = data.live;
            let cur = q.current;
            if let Some(qi) = q.items.get_mut(cur) {
                // Same repair on the queue's own copy: it's what the queue panel renders, what
                // `persist_queue` saves, and what `record_play` writes into On Repeat.
                if qi.video_id == item.video_id {
                    backfill_metadata(
                        qi,
                        data.duration.as_deref(),
                        data.artists.as_deref(),
                        data.is_video,
                        data.is_episode,
                        data.thumbnail.as_deref(),
                    );
                    // The other way: a `/next` reply may have filled in the row during the resolve.
                    adopt_details(&mut item, qi);
                }
            }
        }
        if data.live {
            if let Err(error) = self.reset_tempo(true).await {
                tracing::warn!(%error, "live: tempo stays as it was");
            }
        }
        self.emit_now_playing(&item, &data.stream_client, data.live);
        // The rating just emitted is whatever the row was parsed with, which for a search result
        // or a radio track is nothing at all (issue #93). Ask.
        self.refresh_from_next(&item.video_id, gen);
        // We just told mpv to play, but its `pause` flag was already `false`, so no property event
        // will announce it (see `Player::is_playing`). Say so ourselves — otherwise MPRIS and
        // Discord never learn the track started. After `emit_now_playing`, so the new track is the
        // current one before anything renders it as playing.
        self.media_set_playing(resume);
        self.emit_queue().await;
        self.persist_queue().await;
        // Autoplay early trigger: extend the queue while the tail still plays, so the gapless
        // lookahead can prime into the continuation. The near-tail guard inside makes this a
        // no-op for almost every track start. Detached, never on the caller's path. Dynamic
        // shuffle's top-up rides along, under the same near-zero cost.
        let me = self.clone();
        crate::rt::spawn(async move {
            me.extend_queue_radio(gen).await;
            me.top_up_suggestions().await;
        });
        true
    }

    /// Resolve the next queue item and append it to mpv for a gapless transition. context/14.
    ///
    /// An upcoming track no client can resolve is skipped *here*, while the current track is
    /// still playing — deferring it to the track boundary pauses playback while the whole client
    /// waterfall fails again on the event pump (and used to wedge until a manual skip).
    /// ponytail: at most 3 removals per prime so a network outage can't eat the whole queue.
    async fn prime_lookahead(self: &std::sync::Arc<Self>, gen: u64) {
        // A guest plays whatever the host announces next, and a primed entry would let mpv move on
        // by itself into a track the room may not be playing.
        if self.lt.is_guest().await {
            return;
        }
        // Stopping at the end of this track: nothing may follow it in mpv's playlist.
        if self.sleeps_at_track_end() {
            return;
        }
        for _ in 0..3 {
            let next_idx = {
                let q = self.queue.lock().await;
                // Repeat-one primes nothing: mpv loops the file itself (next_index → None).
                let Some(next) = next_index(q.items.len(), q.current, q.repeat) else { return };
                if q.lookahead_loaded == Some(next) {
                    return; // already primed
                }
                // `enqueue` appends with the deck's options as they are, and a live load left them
                // at the live set (no reconnect). When the broadcast ends the next track comes in
                // through `start_current`, which sets its own.
                if q.live {
                    return;
                }
                next
            };
            self.song_over_video(next_idx).await;
            let (next_video, next_title, next_upload, next_secs) = {
                let q = self.queue.lock().await;
                match q.items.get(next_idx) {
                    Some(item) => (
                        item.video_id.clone(),
                        item.title.clone(),
                        item.is_upload,
                        parse_duration_ms(item.duration.as_deref()) / 1000,
                    ),
                    None => return,
                }
            };
            match self.resolve(&next_video, next_upload, next_secs).await {
                Ok(d) => {
                    self.enqueue_lookahead(gen, next_idx, &next_video, d).await;
                    return;
                }
                Err(e) => {
                    // A song whose stream server is silent may be the first of an outage, and a row
                    // dropped here is gone, so the song after it is asked first.
                    let outage = match &e {
                        ResolveError::StreamSilent(_) => {
                            !self.streams_answer_after(next_idx, &next_video).await
                        }
                        e => e.affects_every_track(),
                    };
                    if outage {
                        // The next track is fine; we just cannot reach YouTube. Removing it here
                        // would delete a good row from the persisted queue, and the retry loop
                        // would do it again to the row that moved up. Leave the queue alone and
                        // let the next prime try again.
                        tracing::warn!(video_id = %next_video, error = %e, "lookahead resolve failed, leaving the queue alone");
                        return;
                    }
                    tracing::warn!(video_id = %next_video, error = %e, "lookahead resolve failed, dropping from queue");
                    if self.generation.load(Ordering::SeqCst) != gen {
                        return;
                    }
                    // The queue can shift under a resolve — only remove the slot if it still
                    // holds the track that failed. (Also refuses next_idx == current, i.e. the
                    // single-item repeat-all case, via remove_from_queue's own guard.)
                    let same = {
                        let q = self.queue.lock().await;
                        q.items.get(next_idx).map(|i| i.video_id == next_video).unwrap_or(false)
                    };
                    if !same {
                        return;
                    }
                    // Box::pin: remove_from_queue can itself re-prime (async recursion).
                    Box::pin(self.remove_from_queue_local(next_idx)).await;
                    self.emit_skip(&next_title, skip_reason(&e));
                }
            }
        }
    }

    /// `silent_id`, at `idx`, got no answer from its stream hosts. Do they answer for the song that
    /// plays after it? A song that needs none (a local file, a cached URL) is no answer.
    async fn streams_answer_after(&self, idx: usize, silent_id: &str) -> bool {
        let after = {
            let q = self.queue.lock().await;
            next_index(q.items.len(), idx, q.repeat).and_then(|i| q.items.get(i)).cloned()
        };
        let Some(after) = after else { return false };
        let secs = parse_duration_ms(after.duration.as_deref()) / 1000;
        let _ = self.resolve(&after.video_id, after.is_upload, secs).await;
        !self.orchestrator.still_silent(silent_id)
    }

    /// Second half of [`Self::prime_lookahead`]: hand the resolved stream to mpv and record it.
    async fn enqueue_lookahead(
        self: &std::sync::Arc<Self>,
        gen: u64,
        next_idx: usize,
        next_video: &str,
        data: PlaybackData,
    ) {
        if self.generation.load(Ordering::SeqCst) != gen {
            return;
        }

        // Headers are global in mpv; the direct-URL clients need none beyond UA, which the
        // current track already set. Just append the URL.
        let stream_url = mpv_stream_url(&data);
        let karaoke_on = self.karaoke_active();
        let dur_secs = {
            let q = self.queue.lock().await;
            q.items
                .get(next_idx)
                .map(|item| parse_duration_ms(item.duration.as_deref()) / 1000)
                .unwrap_or(0)
        };
        let req = karaoke_prepare_request(
            next_video,
            stream_url.clone(),
            &data.stream_url,
            &data.headers,
            dur_secs,
        );

        let mut req2 = None;
        if karaoke_on {
            self.settle_after(next_idx).await;
            let next2_info = {
                let q = self.queue.lock().await;
                next_index(q.items.len(), next_idx, q.repeat).and_then(|idx| {
                    q.items.get(idx).map(|item| {
                        (
                            idx,
                            item.video_id.clone(),
                            item.is_upload,
                            parse_duration_ms(item.duration.as_deref()) / 1000,
                        )
                    })
                })
            };
            if let Some((next2_idx, next2_video, next2_upload, next2_secs)) = next2_info {
                match self.resolve(&next2_video, next2_upload, next2_secs).await {
                    Ok(d2) => {
                        tracing::debug!(target: "app_lib::state", video_id = %next2_video, "karaoke: next2 resolved");
                        if self.generation.load(Ordering::SeqCst) == gen {
                            let stream_url2 = mpv_stream_url(&d2);
                            let same2 = {
                                let q = self.queue.lock().await;
                                q.items
                                    .get(next2_idx)
                                    .map(|i| i.video_id == next2_video)
                                    .unwrap_or(false)
                            };
                            if same2 {
                                req2 = Some(karaoke_prepare_request(
                                    &next2_video,
                                    stream_url2,
                                    &d2.stream_url,
                                    &d2.headers,
                                    next2_secs,
                                ));
                            }
                        }
                    }
                    Err(e) => {
                        tracing::debug!(target: "app_lib::state", video_id = %next2_video, error = %e, "karaoke: next2 unavailable");
                    }
                }
            }
        }

        let _guard = self.reload_mutex.lock().await;
        if self.generation.load(Ordering::SeqCst) != gen {
            return;
        }
        // The track this would go behind is still loading. mpv holds the old one, and an entry
        // appended or preloaded behind it would start or fade in if the old one ends first. Every
        // `start_current` caller primes again once it returns true.
        if self.current_loading() {
            return;
        }
        let mut q = self.queue.lock().await;
        // The queue can change under a resolve (a guest add inserts at current+1) — enqueueing
        // then would gaplessly play the wrong song. Verify the slot still holds the same track.
        if q.items.get(next_idx).map(|i| i.video_id != next_video).unwrap_or(true) {
            tracing::debug!(index = next_idx, "queue changed during lookahead resolve — dropped");
            return;
        }
        // Set while this resolved: the timer clears what is primed under this same lock.
        if self.sleeps_at_track_end() {
            self.unpin_karaoke(PinSlot::Next);
            return;
        }
        // Another prime already claimed this slot while we resolved. Two run concurrently at the
        // autoplay trigger point — `start_current` spawns `extend_queue_radio` (which primes after
        // extending) and its caller primes right after, both on the same generation, so the
        // pre-resolve "already primed" check in `prime_lookahead` can't see the other one. Appending
        // again leaves a *duplicate* entry in mpv's playlist, and since the queue advances one index
        // per end-file, that offsets mpv from `current` for the rest of the session: the dup replays
        // while the UI shows the track after it.
        if q.lookahead_loaded == Some(next_idx) {
            tracing::debug!(
                index = next_idx,
                "lookahead already primed by a concurrent resolve — dropped"
            );
            return;
        }
        // A broadcast is not appended (#424): the player's `load` is what knows a URL is live, and
        // an appended entry inherits the file options and duration handling of the track before
        // it. Left unprimed, it is reached through `start_current` like a first play.
        if data.live {
            tracing::debug!(index = next_idx, "next track is live, not primed");
            self.unpin_karaoke(PinSlot::Next);
            return;
        }
        let url = self.play_url(PinSlot::Next, next_video, &stream_url);
        // A recording's HLS audio (#802) neither, unless crossfade preloads it
        // (`Player::can_enqueue`). Asked of what will play: a ready instrumental is a file.
        if !self.player.can_enqueue(&url) {
            tracing::debug!(index = next_idx, "next track is a playlist, not primed");
            self.unpin_karaoke(PinSlot::Next);
            return;
        }
        let is_karaoke = url != stream_url;
        if self.player.current_path().as_deref() == Some(&url) {
            return;
        }
        // A queue of one on repeat, or the same song twice in a row.
        let again = q.items.get(q.current).is_some_and(|i| i.video_id == next_video);
        let primed = if again {
            self.player.enqueue_again(&url)
        } else if q.runs_into(next_idx) && joins_albums(&self.db) {
            self.player.enqueue_joined(&url)
        } else {
            self.player.enqueue(&url)
        };
        if let Err(e) = primed {
            tracing::warn!(error = %e, "enqueue lookahead failed");
            return;
        }
        q.lookahead_loaded = Some(next_idx);
        q.lookahead_client = Some(data.stream_client.clone());
        q.lookahead_loudness_db = Some(data.loudness_db);
        q.lookahead_playback_ping = data.playback_ping.clone();
        q.karaoke_next = Some(req);
        q.karaoke_next2 = req2;
        let engine_model = self.karaoke_engine().map(|e| e.model());
        q.lookahead_is_karaoke = is_karaoke;
        q.lookahead_karaoke_model = if is_karaoke { engine_model } else { None };
        self.karaoke_push_wants(&q);
        // Same backfill as start_current: a gapless advance emits this item straight from the
        // queue, so the repair has to land before it becomes the current track.
        if let Some(qi) = q.items.get_mut(next_idx) {
            backfill_metadata(
                qi,
                data.duration.as_deref(),
                data.artists.as_deref(),
                data.is_video,
                data.is_episode,
                data.thumbnail.as_deref(),
            );
            // Resolved now, minutes early, so the picture is there the moment the track starts.
            self.attach_video(&qi.video_id, qi.is_video, &url);
            // As early, so that a video that opens on talk opens on the music.
            crate::offtopic::ask(self, qi, data.live);
        }
        tracing::debug!(index = next_idx, "gapless lookahead primed");
    }

    async fn current_item(&self) -> Option<SongItem> {
        let q = self.queue.lock().await;
        q.items.get(q.current).cloned()
    }

    /// Write a rating onto every copy of the track in the queue, the pre-shuffle order included:
    /// `remove_row` finds a row's copy there by equality, so a copy left stale would come back when
    /// shuffle turns off. Answers whether a live row changed.
    pub(crate) async fn set_queue_rating(&self, video_id: &str, rating: innertube::Rating) -> bool {
        let mut q = self.queue.lock().await;
        let q = &mut *q;
        let mut changed = false;
        for item in q.items.iter_mut().filter(|i| i.video_id == video_id) {
            changed |= item.rating != Some(rating);
            item.rating = Some(rating);
        }
        for item in q.shuffle_orig.iter_mut().flatten().filter(|i| i.video_id == video_id) {
            item.rating = Some(rating);
        }
        changed
    }

    /// The track the windows show: another device's while they follow it, else the queue's.
    pub async fn shown_item(&self) -> Option<SongItem> {
        match self.link.remote_view().filter(|_| self.showing_remote()) {
            Some(v) => Some(track_to_song(&v.track)),
            None => self.current_item().await,
        }
    }

    /// [`loudness_gain`] for one track, honouring the `normalize_volume` setting. Off means mpv
    /// gets no `af` at all, so the master plays exactly as mastered: no attenuation, no boost and
    /// no limiter (#298). Every load path routes through here, so the switch cannot half-apply.
    pub fn track_gain(&self, loudness_db: Option<f64>) -> Option<f64> {
        (self.db.get_setting("normalize_volume").as_deref() != Some("false"))
            .then(|| loudness_gain(loudness_db))
            .flatten()
    }

    /// Retune what is already playing after the `normalize_volume` switch moved. The point of the
    /// setting is hearing the same track both ways, so it cannot wait for the next track change.
    pub async fn reapply_gain(&self) {
        let loudness = self.queue.lock().await.current_loudness_db;
        if let Err(e) = self.player.set_gain(self.track_gain(loudness)) {
            tracing::warn!(error = %e, "reapplying loudness gain failed");
        }
    }

    fn karaoke_engine(&self) -> Option<Arc<crate::karaoke::KaraokeEngine>> {
        self.karaoke.get().cloned()
    }

    fn karaoke_active(&self) -> bool {
        self.karaoke_engine().map_or(false, |e| e.is_enabled()) && !crate::http::has_proxy()
    }

    /// What mpv is handed for `video_id` in `slot`: the prepared instrumental when karaoke has
    /// one, pinned so eviction and "Clear cache" cannot delete it while mpv uses it; else
    /// `stream_url`, the caller's one `mpv_stream_url` result (and the slot's pin is dropped).
    /// Never registers a second loopback URL: `attach_video` keys the picture by the exact string
    /// mpv plays.
    fn play_url(&self, slot: PinSlot, video_id: &str, stream_url: &str) -> String {
        if self.karaoke_active() {
            if let Some(engine) = self.karaoke_engine() {
                if let Some(p) = engine.pin(slot, video_id) {
                    return p.to_string_lossy().into_owned();
                }
            }
        }
        self.unpin_karaoke(slot);
        stream_url.to_owned()
    }

    /// `slot` holds no instrumental any more (an original stream, or nothing).
    fn unpin_karaoke(&self, slot: PinSlot) {
        if let Some(engine) = self.karaoke_engine() {
            engine.unpin(slot);
        }
    }

    fn karaoke_push_wants(&self, q: &QueueState) {
        if self.karaoke_active() {
            if let Some(engine) = self.karaoke_engine() {
                let mut reqs = Vec::new();
                if let Some(ref cur) = q.karaoke_cur {
                    reqs.push(cur.clone());
                }
                if let Some(ref next) = q.karaoke_next {
                    reqs.push(next.clone());
                }
                if let Some(ref next2) = q.karaoke_next2 {
                    reqs.push(next2.clone());
                }
                // The current slot is the track playing: its job streams.
                engine.want(reqs, q.karaoke_cur.as_ref().map(|r| r.video_id.clone()));
            }
        }
    }

    pub async fn karaoke_repush_wants(self: &std::sync::Arc<Self>) {
        let q = self.queue.lock().await;
        self.karaoke_push_wants(&q);
    }

    pub async fn reload_current_source(self: &std::sync::Arc<Self>) {
        let gen = self.generation.load(Ordering::SeqCst);
        let Some(item) = self.current_item().await else { return };
        let resolved = self
            .resolve(
                &item.video_id,
                item.is_upload,
                parse_duration_ms(item.duration.as_deref()) / 1000,
            )
            .await;
        if self.generation.load(Ordering::SeqCst) != gen {
            return;
        }
        let data = match resolved {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(error = %e, "reload_current_source resolve failed");
                return;
            }
        };
        let was_paused = self.player.is_paused();
        let was_playing = !was_paused && !self.player.is_idle();
        let pos = self.current_position();
        let stream_url = mpv_stream_url(&data);
        let dur_secs = parse_duration_ms(item.duration.as_deref()) / 1000;
        let req = karaoke_prepare_request(
            &item.video_id,
            stream_url.clone(),
            &data.stream_url,
            &data.headers,
            dur_secs,
        );
        let engine_model = self.karaoke_engine().map(|e| e.model());
        let play_u = self.play_url(PinSlot::Current, &item.video_id, &stream_url);
        let is_karaoke = play_u != stream_url;

        let _guard = self.reload_mutex.lock().await;
        if self.generation.load(Ordering::SeqCst) != gen {
            return;
        }
        let already_loaded = {
            let q = self.queue.lock().await;
            self.player.current_path().as_deref() == Some(&play_u)
                || (q.current_is_karaoke
                    && q.current_karaoke_model == engine_model
                    && q.items.get(q.current).map_or(false, |i| i.video_id == item.video_id))
        };
        if already_loaded {
            let mut q = self.queue.lock().await;
            q.lookahead_loaded = None;
            q.karaoke_cur = Some(req);
            q.current_is_karaoke = is_karaoke;
            q.current_karaoke_model = if is_karaoke { engine_model } else { None };
            self.karaoke_push_wants(&q);
            drop(_guard);
            return;
        }
        if self.player.current_path().as_deref() == Some(&play_u) {
            let mut q = self.queue.lock().await;
            q.lookahead_loaded = None;
            q.lookahead_is_karaoke = false;
            q.lookahead_karaoke_model = None;
            q.karaoke_cur = Some(req);
            q.current_is_karaoke = is_karaoke;
            q.current_karaoke_model = if is_karaoke { engine_model } else { None };
            self.karaoke_push_wants(&q);
            drop(_guard);
            return;
        }
        // `load` replaces mpv's playlist; `prime_lookahead` below queues (and pins) the next again.
        self.unpin_karaoke(PinSlot::Next);
        if let Err(e) = self.player.load(
            &play_u,
            &data.headers,
            self.track_gain(data.loudness_db),
            Some(pos),
            data.live,
        ) {
            self.emit_error(&item.video_id, &e.to_string());
            return;
        }
        // The picture is keyed by the file mpv plays, and that just changed.
        self.attach_video(&item.video_id, item.is_video && !data.live, &play_u);
        // A cached instrumental or the original: not a stream any more.
        if let Some(engine) = self.karaoke_engine() {
            engine.set_playing_stream(None);
        }
        if was_paused {
            let _ = self.player.pause();
        } else if was_playing {
            let _ = self.player.play();
        }
        {
            let mut q = self.queue.lock().await;
            q.lookahead_loaded = None;
            q.lookahead_is_karaoke = false;
            q.lookahead_karaoke_model = None;
            q.karaoke_cur = Some(req);
            q.current_is_karaoke = is_karaoke;
            q.current_karaoke_model = if is_karaoke { engine_model } else { None };
            self.karaoke_push_wants(&q);
        }
        tracing::debug!(target: "app_lib::state", video_id = %item.video_id, karaoke = is_karaoke, position_s = pos, paused = was_paused, "karaoke: current source swapped");
        drop(_guard);
        self.prime_lookahead(gen).await;
    }

    pub async fn set_karaoke_active(self: &std::sync::Arc<Self>, on: bool) -> Result<(), String> {
        let prev = self.karaoke_engine().map_or(false, |e| e.is_enabled());
        let requested = on;
        tracing::trace!(target: "app_lib::karaoke", requested, prev, "karaoke active set");
        if on && crate::http::has_proxy() {
            return Err("proxy".to_string());
        }
        let Some(engine) = self.karaoke_engine() else {
            return Err("load_failed".to_string());
        };
        if on {
            // The first enable loads (and on Windows hashes) the runtime: off the async runtime.
            let preparing = engine.clone();
            crate::rt::spawn_blocking(move || preparing.prepare())
                .await
                .map_err(|e| e.to_string())??;
            // Before any prepared song: without this filter its vocals would play in full.
            self.apply_karaoke_vocals().await.map_err(|e| e.to_string())??;
            engine.set_enabled(true)?;
            self.karaoke_refresh_slots(true).await;
            let should_reload = {
                let q = self.queue.lock().await;
                self.karaoke_push_wants(&q);
                q.items.get(q.current).map_or(false, |item| {
                    (!q.current_is_karaoke || q.current_karaoke_model != Some(engine.model()))
                        && engine.ready_path(&item.video_id).is_some()
                })
            };
            if should_reload {
                self.reload_current_source().await;
            }
        } else {
            engine.set_enabled(false)?;
            let (current_was, next_was) = {
                let mut q = self.queue.lock().await;
                q.karaoke_cur = None;
                q.karaoke_next = None;
                q.karaoke_next2 = None;
                let next_was = q.lookahead_is_karaoke;
                q.lookahead_is_karaoke = false;
                q.lookahead_karaoke_model = None;
                let current_was = q.current_is_karaoke;
                q.current_is_karaoke = false;
                q.current_karaoke_model = None;
                (current_was, next_was)
            };
            if current_was {
                // Reloads the original stream and re-primes the next track from scratch.
                self.reload_current_source().await;
            } else if next_was {
                // Only the queued next track is an instrumental (in mpv's playlist, or on the
                // crossfade deck): swap it for the original stream before it starts playing.
                let gen = self.generation.load(Ordering::SeqCst);
                {
                    let mut q = self.queue.lock().await;
                    q.lookahead_loaded = None;
                    let _ = self.player.clear_playlist();
                }
                self.unpin_karaoke(PinSlot::Next);
                self.prime_lookahead(gen).await;
            }
            self.player.drop_vocals();
        }
        Ok(())
    }

    /// How much of the vocals karaoke leaves in, 0 to 100.
    pub fn karaoke_vocals(&self) -> u8 {
        self.karaoke_vocals.load(Ordering::Relaxed)
    }

    /// Hear the vocals at `percent` in every prepared song from now on, without a gap. A window can
    /// call this for every pixel of a drag; `save` keeps it, which a drag asks for when it ends.
    pub fn set_karaoke_vocals(self: &Arc<Self>, percent: u8, save: bool) {
        let percent = percent.min(100);
        self.karaoke_vocals.store(percent, Ordering::Relaxed);
        if save {
            self.db.set_setting(KARAOKE_VOCALS, &percent.to_string());
        }
        if self.karaoke_active() {
            self.apply_karaoke_vocals();
        }
    }

    /// Bring the player to the latest vocals level. The error is an en.json `karaoke.unavailable.*`
    /// key.
    fn apply_karaoke_vocals(self: &Arc<Self>) -> JoinHandle<Result<(), String>> {
        let st = self.clone();
        crate::rt::spawn_blocking(move || {
            let _turn = st.karaoke_vocals_apply.lock().unwrap();
            st.player.set_vocals(f64::from(st.karaoke_vocals()) / 100.0).map_err(|e| {
                tracing::warn!(target: "app_lib::karaoke", error = %e, "karaoke vocals level");
                "load_failed".to_string()
            })
        })
    }

    pub async fn karaoke_retry_failed(self: &std::sync::Arc<Self>) {
        if !self.karaoke_active() {
            return;
        }
        let Some(engine) = self.karaoke_engine() else {
            return;
        };
        if !engine.is_enabled() {
            return;
        }
        let count = engine.clear_failed();
        tracing::debug!(target: "app_lib::karaoke", count, "karaoke retry requested");

        self.karaoke_refresh_slots(false).await;

        let q = self.queue.lock().await;
        self.karaoke_push_wants(&q);
    }

    async fn karaoke_refresh_slots(self: &std::sync::Arc<Self>, only_missing: bool) {
        let next = {
            let q = self.queue.lock().await;
            next_index(q.items.len(), q.current, q.repeat)
        };
        if let Some(next) = next {
            self.settle_after(next).await;
        }
        let (cur_info, next_info, next2_info, next_idx) = {
            let q = self.queue.lock().await;
            let cur = if only_missing && q.karaoke_cur.is_some() {
                None
            } else {
                karaoke_slot_info(&q, q.current)
            };
            let next_idx = next_index(q.items.len(), q.current, q.repeat);
            let next = if only_missing && q.karaoke_next.is_some() {
                None
            } else {
                next_idx.and_then(|n_idx| karaoke_slot_info(&q, n_idx))
            };
            let next2 = if only_missing && q.karaoke_next2.is_some() {
                None
            } else {
                next_idx
                    .and_then(|n_idx| next_index(q.items.len(), n_idx, q.repeat))
                    .and_then(|n2_idx| karaoke_slot_info(&q, n2_idx))
            };
            (cur, next, next2, next_idx)
        };

        if let Some(info) = cur_info {
            if let Some(req) = self.karaoke_request_for(info).await {
                let mut q = self.queue.lock().await;
                if !only_missing || q.karaoke_cur.is_none() {
                    q.karaoke_cur = Some(req);
                }
            }
        }

        if let Some(info) = next_info {
            let vid = info.0.clone();
            if let Some(req) = self.karaoke_request_for(info).await {
                let mut q = self.queue.lock().await;
                if !only_missing || q.karaoke_next.is_none() {
                    if let Some(n_idx) = next_idx {
                        if q.items.get(n_idx).map_or(false, |i| i.video_id == vid) {
                            q.karaoke_next = Some(req);
                        }
                    }
                }
            }
        }

        if let Some(info) = next2_info {
            if let Some(req) = self.karaoke_request_for(info).await {
                let mut q = self.queue.lock().await;
                if !only_missing || q.karaoke_next2.is_none() {
                    q.karaoke_next2 = Some(req);
                }
            }
        }
    }

    async fn karaoke_request_for(
        self: &std::sync::Arc<Self>,
        info: (String, bool, u64),
    ) -> Option<crate::karaoke::PrepareRequest> {
        let (vid, upload, secs) = info;
        if let Ok(data) = self.resolve(&vid, upload, secs as i64).await {
            let stream_url = mpv_stream_url(&data);
            Some(karaoke_prepare_request(
                &vid,
                stream_url,
                &data.stream_url,
                &data.headers,
                secs as i64,
            ))
        } else {
            None
        }
    }

    /// Called right after the engine is managed (lib.rs). Without one there is nothing to listen
    /// to: karaoke is simply unavailable, so log it and return instead of polling for it.
    pub fn spawn_karaoke_listener(self: &std::sync::Arc<Self>) {
        let Some(engine) = self.karaoke_engine() else {
            tracing::warn!(target: "app_lib::karaoke", "karaoke engine missing; ready events off");
            return;
        };
        let me = self.clone();
        let mut streams = engine.subscribe_stream();
        crate::rt::spawn(async move {
            loop {
                match streams.recv().await {
                    Ok(crate::karaoke::StreamEvent::Progress { video_id, url, rate }) => {
                        me.karaoke_stream_progress(&video_id, &url, rate).await;
                    }
                    Ok(crate::karaoke::StreamEvent::Abandoned { video_id }) => {
                        if me.karaoke_engine().is_some_and(|e| e.take_playing_stream(&video_id)) {
                            me.karaoke_stream_fallback(&video_id).await;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let me = self.clone();
        crate::rt::spawn(async move {
            let mut rx = engine.subscribe_ready();
            loop {
                match rx.recv().await {
                    Ok(video_id) => {
                        me.on_karaoke_ready(&video_id).await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }
        });
    }

    /// More of the playing track's instrumental can be played (`karaoke::KaraokeStream`). Switch
    /// to it once it is outrunning playback and far enough ahead that playback won't catch up:
    /// that is seconds after turning karaoke on, instead of after the whole song.
    async fn karaoke_stream_progress(
        self: &std::sync::Arc<Self>,
        video_id: &str,
        url: &str,
        rate: f64,
    ) {
        /// Seconds the stream must be ahead of playback at the switch. It only grows after.
        const LEAD: f64 = 5.0;
        /// The stream must be made at least this much faster than it plays, or playback would
        /// catch up before the song ends (Best on a processor): those wait for the whole song.
        const MIN_RATE: f64 = 1.2;
        if rate < MIN_RATE || !self.karaoke_active() {
            return;
        }
        let Some(engine) = self.karaoke_engine() else { return };
        if engine.stream_ready_secs(video_id, self.current_position()) < LEAD {
            return;
        }
        let gen = self.generation.load(Ordering::SeqCst);
        let _guard = self.reload_mutex.lock().await;
        if self.generation.load(Ordering::SeqCst) != gen {
            return;
        }
        let (is_video, loudness) = {
            let q = self.queue.lock().await;
            let Some(item) = q.items.get(q.current) else { return };
            if item.video_id != video_id || q.current_is_karaoke {
                return;
            }
            (item.is_video, q.current_loudness_db)
        };
        let pos = self.current_position();
        if engine.stream_ready_secs(video_id, pos) < LEAD {
            return;
        }
        let was_paused = self.player.is_paused();
        // `load` replaces mpv's playlist; `prime_lookahead` below queues the next again.
        self.unpin_karaoke(PinSlot::Next);
        engine.start_stream_at(video_id, pos);
        if let Err(e) = self.player.load_wav_stream(url, self.track_gain(loudness), Some(pos)) {
            tracing::warn!(target: "app_lib::karaoke", error = %e, "karaoke stream load failed");
            return;
        }
        self.attach_video(video_id, is_video, url);
        if was_paused {
            let _ = self.player.pause();
        }
        engine.set_playing_stream(Some(video_id.to_string()));
        {
            let mut q = self.queue.lock().await;
            q.lookahead_loaded = None;
            q.lookahead_is_karaoke = false;
            q.lookahead_karaoke_model = None;
            q.current_is_karaoke = true;
            q.current_karaoke_model = Some(engine.model());
        }
        let _ = self
            .app
            .emit("karaoke-streaming", serde_json::json!({ "videoId": video_id, "on": true }));
        tracing::debug!(target: "app_lib::karaoke", video_id, position_s = pos, rate, "karaoke: playing the stream");
        drop(_guard);
        self.prime_lookahead(gen).await;
    }

    /// A track just started: switch to its stream now if it already has one far enough along,
    /// rather than at its job's next chunk.
    async fn karaoke_check_current_stream(self: &std::sync::Arc<Self>) {
        let Some(engine) = self.karaoke_engine() else { return };
        let Some(item) = self.current_item().await else { return };
        if let Some((url, rate)) = engine.stream_for(&item.video_id) {
            self.karaoke_stream_progress(&item.video_id, &url, rate).await;
        }
    }

    /// Playback was on `video_id`'s stream and can't stay there: the job stopped, or a seek went
    /// where nothing is written yet. Back to the cached instrumental if it is done, else the
    /// original; the job goes on from the new spot, so the stream's progress switches over again a
    /// few chunks later (#662). The caller has taken the playing stream (`take_playing_stream`), so
    /// this runs once.
    async fn karaoke_stream_fallback(self: &std::sync::Arc<Self>, video_id: &str) {
        let was_current = {
            let mut q = self.queue.lock().await;
            let current = q.items.get(q.current).is_some_and(|i| i.video_id == video_id);
            if current && q.current_is_karaoke {
                q.current_is_karaoke = false;
                q.current_karaoke_model = None;
            }
            current
        };
        let _ = self
            .app
            .emit("karaoke-streaming", serde_json::json!({ "videoId": video_id, "on": false }));
        if was_current {
            tracing::debug!(target: "app_lib::karaoke", video_id, "karaoke: off the stream");
            self.reload_current_source().await;
        }
    }

    async fn on_karaoke_ready(self: &std::sync::Arc<Self>, video_id: &str) {
        if !self.karaoke_active() {
            return;
        }
        let engine_model = self.karaoke_engine().map(|e| e.model());
        let already_loaded =
            self.karaoke_engine().and_then(|e| e.ready_path(video_id)).map_or(false, |p| {
                self.player.current_path().as_deref() == Some(p.to_str().unwrap_or(""))
            });
        if already_loaded {
            return;
        }
        let (is_current, is_next, primed, lookahead_karaoke, lookahead_model_matches) = {
            let q = self.queue.lock().await;
            let current_id = q.items.get(q.current).map(|i| i.video_id.as_str());
            let next_id =
                q.lookahead_loaded.and_then(|idx| q.items.get(idx)).map(|i| i.video_id.as_str());
            let primed = q.lookahead_loaded.is_some();
            let current_matches = current_id == Some(video_id)
                && (!q.current_is_karaoke || q.current_karaoke_model != engine_model);
            let _next_matches = next_id == Some(video_id)
                && primed
                && (!q.lookahead_is_karaoke || q.lookahead_karaoke_model != engine_model);
            (
                current_matches,
                next_id == Some(video_id),
                primed,
                q.lookahead_is_karaoke,
                q.lookahead_karaoke_model == engine_model,
            )
        };
        if is_current {
            self.reload_current_source().await;
        } else if is_next && primed && (!lookahead_karaoke || !lookahead_model_matches) {
            let gen = self.generation.load(Ordering::SeqCst);
            {
                let mut q = self.queue.lock().await;
                q.lookahead_loaded = None;
                q.lookahead_is_karaoke = false;
                q.lookahead_karaoke_model = None;
                let _ = self.player.clear_playlist();
            }
            self.prime_lookahead(gen).await;
        }
    }

    pub async fn karaoke_on_model_switch(self: &std::sync::Arc<Self>) {
        if !self.karaoke_active() {
            return;
        }
        let Some(engine) = self.karaoke_engine() else {
            return;
        };
        let cur_id = {
            let q = self.queue.lock().await;
            q.items.get(q.current).map(|i| i.video_id.clone())
        };
        if let Some(vid) = cur_id {
            if engine.ready_path(&vid).is_some() {
                self.reload_current_source().await;
            }
        }
        let next_info = {
            let q = self.queue.lock().await;
            q.lookahead_loaded.and_then(|idx| q.items.get(idx).map(|i| (idx, i.video_id.clone())))
        };
        if let Some((_idx, next_vid)) = next_info {
            if engine.ready_path(&next_vid).is_some() {
                let gen = self.generation.load(Ordering::SeqCst);
                {
                    let mut q = self.queue.lock().await;
                    q.lookahead_loaded = None;
                    q.lookahead_is_karaoke = false;
                    q.lookahead_karaoke_model = None;
                    let _ = self.player.clear_playlist();
                }
                self.prime_lookahead(gen).await;
            }
        }
    }

    // --- events (context/11 UI contract) ----------------------------------------------------

    /// Everything the `now-playing` event carries. Shared with [`Self::playback_snapshot`] so a
    /// window that asks for the current track can't be told a different shape than one that
    /// listened for it.
    fn now_playing_json(item: &SongItem, stream_client: &str, live: bool) -> serde_json::Value {
        serde_json::json!({
            "videoId": item.video_id,
            "title": item.title,
            "artists": item.artists,
            "artistId": item.artist_id,
            // Per-artist links, so a collab in the player bar navigates like it does in a row.
            "artistRuns": item.artist_runs,
            "thumbnail": item.thumbnail,
            "duration": item.duration,
            // The lyrics fetch needs it on a gapless advance, where the queue event that would
            // carry it lands after this one.
            "album": item.album,
            "streamClient": stream_client,
            "rating": item.rating,
            // YouTube's own `musicVideoType` says this track is a video upload, not the generated
            // audio track, which is what the player view's music-video mode gates on (plan 031).
            "isVideo": item.is_video,
            // Podcast controls in the transport (#500).
            "isEpisode": item.is_episode,
            // A broadcast on air: no length, nothing to seek, a Live badge for the bar (#424).
            "live": live,
        })
    }

    /// What a window that opened mid-playback missed. Events are fire-and-forget, so the mini
    /// player (a second webview, created long after the track started) and the main window on a
    /// cold start both have to ask once instead of guessing.
    pub async fn playback_snapshot(&self) -> serde_json::Value {
        let (speed, semitones, reverb) = self.player.playback_params();
        if let Some(v) = self.link.remote_view().filter(|_| self.showing_remote()) {
            return serde_json::json!({
                "now": Self::now_playing_json(&track_to_song(&v.track), "remote", false),
                "paused": !v.playing,
                "position": v.position_ms as f64 / 1000.0,
                "duration": remote_duration_ms(&v) as f64 / 1000.0,
                "volume": saved_volume(&self.db),
                "speed": speed,
                "semitones": semitones,
                "reverb": reverb,
                "live": false,
            });
        }
        let (duration, item, live) = {
            let q = self.queue.lock().await;
            (q.duration, q.items.get(q.current).cloned(), q.live)
        };
        serde_json::json!({
            "now": item.as_ref().map(|i| Self::now_playing_json(i, "current", live)),
            "paused": !self.is_playing.load(Ordering::Relaxed),
            "position": self.current_position(),
            // 0 until mpv loads the file, which a restored track waits for until play (#502).
            "duration": if duration > 0.0 { duration } else { item.as_ref().map_or(0.0, row_secs) },
            "volume": saved_volume(&self.db),
            "speed": speed,
            "semitones": semitones,
            "reverb": reverb,
        })
    }

    /// Ask YouTube what the current track's rating actually is, and tell every window if it
    /// differs from the snapshot they were just handed. Issue #93.
    ///
    /// A `SongItem`'s `rating` is only ever a snapshot of the response that produced the row, and
    /// most rows state nothing at all: search rows carry no `likeStatus` (0 of 29) and `/next`
    /// panel rows carry none either (0 of 50), both live-checked 2026-08-24, so a liked song
    /// played from search or reached by autoplay renders exactly like an unrated one. A restored
    /// queue's rating is worse than absent: it is however old the database is, so a like made on
    /// the phone since never shows up. The authority is a bare `next(videoId)`'s
    /// `playerOverlays…likeButtonRenderer` (~4 KB gzipped), which is what YouTube Music's own
    /// player bar draws from.
    ///
    /// Detached and doubly guarded: nothing waits on it, a skip during the round trip discards the
    /// answer (`generation`), and so does a rating the user set meanwhile (`rate_epoch`).
    ///
    /// The same reply carries the track's Song/Video twin on accounts YouTube pairs them for, so
    /// it fills that in too, at no extra request (#520), and the album and artist links a song
    /// started from a linked phone comes without ([`adopt_details`]). A queue played from a
    /// playlist also asks the playlist, which can pair the track differently
    /// ([`Self::refresh_playlist_twins`]).
    fn refresh_from_next(self: &std::sync::Arc<Self>, video_id: &str, gen: u64) {
        // Signed out there is no rating to be wrong about and no twin to learn (signed-out `/next`
        // never wraps a row), and a local file is not a videoId YouTube has ever heard of.
        if !self.it.is_logged_in() || crate::local::is_local_song(video_id) {
            return;
        }
        self.refresh_playlist_twins(video_id);
        let me = self.clone();
        let video_id = video_id.to_owned();
        crate::rt::spawn(async move {
            let Some(client) = me.clients.get(innertube::METADATA_CLIENT) else { return };
            let epoch = me.rate_epoch.load(Ordering::SeqCst);
            // No playlist id: the bare form is ~25x smaller than the radio one (4 KB vs 100 KB
            // gzipped), and it is the request the web client sends for the track itself.
            let next = match me.it.next(client, Some(&video_id), None).await {
                Ok(next) => next,
                Err(e) => {
                    tracing::debug!(error = %e, "next refresh failed; keeping the snapshot");
                    return;
                }
            };
            // The track's other version, on accounts YouTube pairs them for (#520). The radio
            // started from a music video wraps nothing, so this is the only place a video played
            // on its own learns its song. A fact about the id, so no generation check.
            if let Some(seed) = next.items.iter().find(|i| i.video_id == video_id) {
                let learned = {
                    let mut q = me.queue.lock().await;
                    let q = &mut *q;
                    let mut learned = false;
                    let had_album = q.knows_album();
                    let rows = q.items.iter_mut().chain(q.shuffle_orig.iter_mut().flatten());
                    for item in rows.filter(|i| i.video_id == video_id) {
                        learned |= adopt_twin(item, seed);
                        learned |= adopt_details(item, seed);
                    }
                    if !had_album {
                        me.announce_album(q);
                    }
                    learned
                };
                if learned {
                    me.emit_queue().await;
                }
            }
            let Some(rating) = next.rating else { return };
            if me.generation.load(Ordering::SeqCst) != gen
                || me.rate_epoch.load(Ordering::SeqCst) != epoch
            {
                return;
            }
            // Write it back to every copy in the queue as well: that is what the queue panel
            // renders, what `persist_queue` saves, and what the next `now-playing` emits.
            if !me.set_queue_rating(&video_id, rating).await {
                return;
            }
            // Not persisted on purpose: `persist_fingerprint` excludes `rating`, and this runs on
            // every track start anyway, so a stored copy would only ever be the stale one again.
            let _ =
                me.app.emit("rating", serde_json::json!({ "videoId": video_id, "rating": rating }));
        });
    }

    /// The Song/Video twins the queue's own playlist gives the playing track and the rows after it
    /// (#542). On its own, `/next` pairs a song with its main video or with nothing, so a playlist
    /// holding another video of the song, or a video of a song with no main one, lost that video:
    /// only a request naming the playlist pairs each entry with what the playlist holds. Those
    /// pairs win over the bare reply's ([`adopt_playlist_twins`]).
    ///
    /// One reply covers the playlist from the top to ~49 rows past the track asked about
    /// (live-checked 2026-11-07: 50 rows for the first, 99 for the 50th), so a playlist played in
    /// order asks once per window. Detached like the rating: nothing waits on it.
    fn refresh_playlist_twins(self: &std::sync::Arc<Self>, video_id: &str) {
        let me = self.clone();
        let video_id = video_id.to_owned();
        crate::rt::spawn(async move {
            let (playlist, epoch) = {
                let mut q = me.queue.lock().await;
                let q = &mut *q;
                let Some(playlist) = playlist_context(q.source_id.as_deref()) else { return };
                // A manual add or an autoplay track isn't in the playlist to ask about.
                let from_playlist = q.items.get(q.current).is_some_and(|i| {
                    i.video_id == video_id && !i.queued && !i.queued_end && !i.autoplay
                });
                if !from_playlist {
                    return;
                }
                if q.paired.0 != q.epoch {
                    q.paired = (q.epoch, HashSet::new());
                }
                // Marked before the request, so a failed one isn't retried on every replay.
                if !q.paired.1.insert(video_id.clone()) {
                    return;
                }
                (playlist, q.epoch)
            };
            let Some(client) = me.clients.get(innertube::METADATA_CLIENT) else { return };
            let next = match me.it.next(client, Some(&video_id), Some(&playlist)).await {
                Ok(next) => next,
                Err(e) => {
                    tracing::debug!(error = %e, "playlist next failed; keeping the twins we have");
                    return;
                }
            };
            let learned = {
                let mut q = me.queue.lock().await;
                let q = &mut *q;
                if q.epoch != epoch {
                    return; // another queue now
                }
                for item in &next.items {
                    q.paired.1.insert(item.video_id.clone());
                    q.paired.1.extend(item.counterpart.clone());
                }
                let rows = q.items.iter_mut().chain(q.shuffle_orig.iter_mut().flatten());
                let twins = adopt_playlist_twins(rows, &next.items);
                // Playlist rows carry no year; this reply's rows do, for the window it covers (#664).
                // A row holding the video twin takes its song's details; its own id still wins.
                let mut by_id: std::collections::HashMap<&str, &SongItem> =
                    next.items.iter().map(|i| (i.video_id.as_str(), i)).collect();
                for i in &next.items {
                    if let Some(twin) = &i.counterpart {
                        by_id.entry(twin.as_str()).or_insert(i);
                    }
                }
                let mut details = false;
                let had_album = q.knows_album();
                for row in q.items.iter_mut().chain(q.shuffle_orig.iter_mut().flatten()) {
                    if let Some(from) = by_id.get(row.video_id.as_str()) {
                        details |= adopt_details(row, from);
                    }
                }
                if !had_album {
                    me.announce_album(q);
                }
                (twins, details)
            };
            let (learned, details) = learned;
            if !learned && !details {
                return;
            }
            // Rows still to come take the version "Play the video first" picks, as album rows do.
            // Only with music videos on: off, a video the user put in a playlist stays what it was.
            let moved = learned
                && me.db.get_setting("music_videos").as_deref() == Some("true")
                && me.apply_version_preference().await;
            if !moved {
                me.emit_queue().await;
            }
        });
    }

    /// The playing track learned its album after Last.fm, Discord and the OS media widget were
    /// told it has none. Takes the locked queue, so it can't overtake the next track's `set_track`
    /// / `set_metadata`. Not while the track loads: they still show the one before it, and
    /// `start_current` announces it with what its row learned meanwhile.
    fn announce_album(&self, q: &QueueState) {
        if self.current_loading() {
            return;
        }
        let Some(playing) = q.items.get(q.current) else { return };
        let Some(album) = playing.album.as_deref() else { return };
        // The widget keeps a linked device's song while the windows show it, as `emit_now_playing`.
        if let Some(m) = self.media.as_ref().filter(|_| !self.showing_remote()) {
            m.set_album(album);
        }
        if let Some(d) = &self.discord {
            d.set_album(&playing.video_id, album);
        }
        self.lastfm.set_album(&playing.video_id, album);
    }

    fn emit_now_playing(&self, item: &SongItem, stream_client: &str, live: bool) {
        self.emit_own("now-playing", Self::now_playing_json(item, stream_client, live));
        self.emit_own("playback-state", "playing");
        // Push the same metadata to the OS media widget (context/16) and Discord. The widget keeps
        // showing a linked device's song while the windows do.
        if !self.showing_remote() {
            self.media_show(item);
            self.app.now_playing(Some(item));
        }
        if let Some(d) = &self.discord {
            d.set_track(item);
        }
        // A restored queue is paused at launch: nothing started, so nothing to announce.
        if stream_client != "restored"
            && self.db.get_setting("track_notifications").as_deref() == Some("true")
        {
            // A gapless advance or a Listen Together host's change started on its own, so with the
            // opt-in it notifies even with Limusic in front (#94). Ceiling: the rare non-primed
            // advance at track end comes through `start_current` like a user's pick, and stays
            // background-only.
            let even_focused = matches!(stream_client, "gapless" | "listen-together")
                && self.db.get_setting("track_notifications_focused").as_deref() == Some("true");
            self.app.notify_track(&item.title, &item.artists, even_focused);
        }
        // Same for Last.fm: a restored track announced as "now playing" puts a song nobody started
        // on the user's public profile. Pressing play runs `start_current`, which lands here again.
        if stream_client != "restored" {
            self.lastfm.set_track(item);
            self.friends.song(item);
            crate::offtopic::playing(self, item, live);
        }
        // New track ⇒ let the next position tick through immediately instead of waiting out the
        // ~1s throttle, so a restored seek position (and the play-state self-heal) lands at once.
        self.last_media_push.store(0, Ordering::Relaxed);
        *self.last_media_state.lock().unwrap() = None;
    }

    /// The OS media widget's track (context/16).
    fn media_show(&self, item: &SongItem) {
        if let Some(m) = &self.media {
            // MPRIS/SMTC want a URL; a local track's artwork is a path, so hand it a file:// one.
            // Scheme, not leading slash: a Windows cover path is `C:\...`, and SMTC drops the whole
            // metadata update (cover included) when the thumbnail URI won't parse.
            let cover = item.thumbnail.as_ref().map(|t| {
                if t.contains("://") {
                    crate::media::cover_url(t)
                } else {
                    format!("file://{t}")
                }
            });
            m.set_metadata(&item.title, &item.artists, item.album.as_deref(), cover.as_deref());
        }
    }

    /// Push the volume to MPRIS (#220). Called after every change, wherever it came from.
    pub fn media_set_volume(&self, volume: i64) {
        if let Some(m) = &self.media {
            m.set_volume(volume);
        }
        // Every volume change lands here (slider, hotkeys, MPRIS, a remote): the link's player
        // reports it, so the phone's slider follows.
        let mut v = Playback::new(PlaybackKind::SetVolume);
        v.volume = volume as f64 / 100.0;
        self.link.publish(v);
    }

    /// Read, change, set, persist and echo the volume, the same as a slider commit. Serialized: each
    /// press is its own task, so a held key would otherwise lose steps and two mutes could both mute.
    pub fn change_volume(&self, f: impl FnOnce(i64) -> i64) {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap();
        let volume = f(self.player.volume()).clamp(0, 100);
        if self.player.set_volume(volume).is_ok() {
            if volume > 0 {
                LAST_NONZERO_VOLUME.store(volume, Ordering::Relaxed);
            }
            self.db.set_setting("volume", &volume.to_string());
            let _ = self.app.emit("volume", volume);
            self.media_set_volume(volume);
        }
    }

    pub fn equalizer(&self) -> Equalizer {
        self.equalizer.lock().unwrap().clone()
    }

    /// Hear `eq` from now on. The value is taken at once and the player follows on a thread, so a
    /// window can call this for every pixel of a drag; `save` keeps it for the next start, which a
    /// drag asks for when it ends. The answer is whether the player can do it at all.
    pub fn set_equalizer(
        self: &Arc<Self>,
        eq: Equalizer,
        save: bool,
    ) -> JoinHandle<Result<(), String>> {
        if save {
            self.db.set_setting(crate::equalizer::KEY, &serde_json::json!(eq).to_string());
        }
        *self.equalizer.lock().unwrap() = eq;
        self.apply_equalizer()
    }

    /// Hold the equalizer off, at the level it plays at, for as long as `on`.
    pub fn hear_original(self: &Arc<Self>, on: bool) {
        self.equalizer_original.store(on, Ordering::Relaxed);
        self.apply_equalizer();
    }

    /// Bring the player to the latest equalizer.
    pub fn apply_equalizer(self: &Arc<Self>) -> JoinHandle<Result<(), String>> {
        let st = self.clone();
        crate::rt::spawn_blocking(move || {
            let _turn = st.equalizer_apply.lock().unwrap();
            let curve = st.equalizer().curve(st.equalizer_original.load(Ordering::Relaxed));
            st.player.set_equalizer(&curve).map_err(|e| {
                tracing::warn!(error = %e, "equalizer");
                e.to_string()
            })
        })
    }

    pub async fn set_playback_params(
        &self,
        speed: f64,
        semitones: i32,
        reverb: player::Reverb,
    ) -> Result<(), String> {
        let _effects = self.playback_effects.lock().await;
        self.apply_playback_params(speed, semitones, reverb).await
    }

    /// The lyric editor's tempo while it drives the player, `None` for the listener's own back.
    /// What is wanted is noted at once, and each call applies the latest: Preview pressed twice in
    /// a row used to read the speed before the first change was in, and took the editor's slow one
    /// for the listener's from then on (#1103).
    pub fn hold_tempo(
        self: &Arc<Self>,
        speed: Option<f64>,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send + 'static {
        self.held_tempo.lock().unwrap().wanted = speed;
        let st = self.clone();
        async move {
            let _effects = st.playback_effects.lock().await;
            let (now, semitones, reverb) = st.player.playback_params();
            let (wanted, own) = {
                let mut held = st.held_tempo.lock().unwrap();
                if held.wanted.is_some() {
                    held.own.get_or_insert(now);
                }
                (held.wanted, held.own)
            };
            let Some(to) = wanted.or(own) else { return Ok(()) };
            if to != now {
                if let Err(e) = st.apply_playback_params(to, semitones, reverb).await {
                    tracing::warn!(error = %e, now, to, "tempo");
                    return Err(e);
                }
            }
            if wanted.is_none() {
                st.held_tempo.lock().unwrap().own = None;
            }
            Ok(())
        }
    }

    // Caller holds playback_effects through the update and notification so two windows cannot
    // emit confirmations out of order. The room reset uses this same path before shared playback.
    async fn apply_playback_params(
        &self,
        speed: f64,
        semitones: i32,
        reverb: player::Reverb,
    ) -> Result<(), String> {
        if self.lt.in_room().await && speed != 1.0 {
            return Err("Tempo cannot be changed during shared listening".into());
        }
        self.player.set_playback_params(speed, semitones, reverb).map_err(|e| e.to_string())?;
        self.media_refresh_timing().await;
        let _ = self.app.emit(
            "playback-params",
            serde_json::json!({ "speed": speed, "semitones": semitones, "reverb": reverb }),
        );
        Ok(())
    }

    /// Back to 1x in a listening room, or for a broadcast (`live`, #424): played faster, a live
    /// stream catches up with its own live edge within seconds and stalls on every segment.
    async fn reset_tempo(&self, live: bool) -> Result<(), String> {
        let _effects = self.playback_effects.lock().await;
        let (speed, semitones, reverb) = self.player.playback_params();
        if live || self.lt.in_room().await {
            // Nor does the lyric editor bring another one back afterwards.
            if let Some(own) = &mut self.held_tempo.lock().unwrap().own {
                *own = 1.0;
            }
            if speed != 1.0 {
                self.apply_playback_params(1.0, semitones, reverb).await?;
            }
        }
        Ok(())
    }

    /// Tempo changes do not emit a new mpv duration; refresh OS and Discord timelines immediately.
    pub async fn media_refresh_timing(&self) {
        let secs = self.queue.lock().await.duration;
        let speed = self.player.speed();
        if let Some(m) = &self.media {
            if secs > 0.0 {
                m.set_duration(secs, speed);
            }
            self.media_set_playing(self.is_playing.load(Ordering::Relaxed));
        }
        if let Some(d) = &self.discord {
            if secs > 0.0 {
                d.set_duration(secs, speed);
            }
            d.set_position(self.current_position(), speed);
        }
    }

    /// Push play/pause state + the current position to the OS media controls (context/16) and
    /// Discord. The single choke point for play/pause, so both stay in step with mpv. Discord gets
    /// the flag only — its position flows exclusively through the ticks, so a stale
    /// `current_position()` here (the last tick can predate a track change) can't poison its
    /// timeline.
    pub fn media_set_playing(&self, playing: bool) {
        // Any play, the user's or ours, ends our claim on the pause, so a manual resume followed
        // by a manual pause is never undone by the watcher.
        if playing {
            self.auto_paused.store(false, Ordering::Relaxed);
        }
        self.is_playing.store(playing, Ordering::Relaxed);
        if let Some(m) = &self.media {
            let pos = self.current_position();
            // Record what the controls now hold, or the next tick would repeat this very push.
            let speed = self.player.speed();
            *self.last_media_state.lock().unwrap() = Some(MediaPush::new(playing, pos, speed));
            m.set_playback(playing, pos, speed);
        }
        self.app.set_playing(playing);
        #[cfg(any(target_os = "linux", windows))]
        crate::inhibit::set_playing(playing);
        if let Some(d) = &self.discord {
            d.set_playing(playing);
        }
        self.friends.playing(playing);
    }

    /// Toggle Discord presence at runtime (the `discord_rpc` setting). Turning it off clears the
    /// presence and closes the socket; turning it on re-pushes the current track.
    pub fn set_discord_enabled(&self, on: bool) {
        if let Some(d) = &self.discord {
            d.set_enabled(on && !self.db.private_session());
        }
    }

    /// Private session on or off (D202). While it is on nothing that plays reaches YouTube's
    /// history, the listens on this computer (stats, On Repeat), Last.fm, ListenBrainz, Discord or
    /// friends. The track playing as it starts or ends stays out too: part of it was private.
    pub fn set_private(&self, on: bool) {
        self.db.set_setting(crate::db::PRIVATE_KEY, if on { "true" } else { "false" });
        self.history_pinged.store(true, Ordering::Relaxed);
        self.end_listen();
        // A watch of no play: what is left of this one is never reported, not even its end.
        *self.watch.lock().unwrap() = Watch::new(String::new(), std::time::Instant::now());
        self.lastfm.set_private(on);
        self.friends.set_private(on);
        self.set_discord_enabled(self.db.get_setting("discord_rpc").as_deref() == Some("true"));
    }

    /// Whether presence is live right now: switched on, and the Discord app running.
    pub fn discord_connected(&self) -> bool {
        self.discord.as_ref().is_some_and(|d| d.connected())
    }

    /// Turn auto-pause on or off at runtime (the `auto_pause_other_audio` setting). Turning it on
    /// acts at once if other media is already playing; turning it off drops our claim on any pause
    /// we made and leaves playback as it is.
    pub fn set_auto_pause_enabled(self: &Arc<Self>, on: bool) {
        self.auto_pause_enabled.store(on, Ordering::Relaxed);
        self.auto_pause_gen.fetch_add(1, Ordering::SeqCst); // cancels anything pending
        if on {
            if self.external_audio.load(Ordering::Relaxed) {
                self.schedule_auto_pause(true);
            }
        } else {
            self.auto_paused.store(false, Ordering::Relaxed);
            // The watcher reports nothing while the setting is off, so a stale "something is playing"
            // must not survive until the next time it is turned on.
            self.external_audio.store(false, Ordering::Relaxed);
        }
    }

    /// Whether the `auto_pause_other_audio` setting is on. The watcher thread only polls the OS
    /// while it is.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub fn auto_pause_enabled(&self) -> bool {
        self.auto_pause_enabled.load(Ordering::Relaxed)
    }

    /// Called by the platform watcher whenever it learns whether another app is playing media.
    /// Repeats of the same answer are ignored, so a chatty watcher can't keep restarting the delay.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub fn on_external_audio(self: &Arc<Self>, active: bool) {
        if self.external_audio.swap(active, Ordering::Relaxed) == active {
            return;
        }
        self.schedule_auto_pause(active);
    }

    fn schedule_auto_pause(self: &Arc<Self>, active: bool) {
        let generation = self.auto_pause_gen.fetch_add(1, Ordering::SeqCst) + 1;
        if !self.auto_pause_enabled.load(Ordering::Relaxed) {
            return;
        }
        let me = self.clone();
        crate::rt::spawn(async move {
            tokio::time::sleep(if active { AUTO_PAUSE_DELAY } else { AUTO_RESUME_DELAY }).await;
            if me.auto_pause_gen.load(Ordering::SeqCst) != generation
                || !me.auto_pause_enabled.load(Ordering::Relaxed)
            {
                return;
            }
            me.apply_external_audio(active).await;
        });
    }

    async fn apply_external_audio(self: &Arc<Self>, active: bool) {
        // A host's pause would stop the whole Listen Together room, and while the bar shows another
        // device this desktop's player is not what the user is controlling.
        if self.lt.in_room().await || self.showing_remote() {
            return;
        }
        if active {
            if self.player.is_idle() || self.player.is_paused() {
                return;
            }
            self.auto_paused.store(true, Ordering::Relaxed);
            let _ = self.player.pause();
        } else if self.auto_paused.swap(false, Ordering::Relaxed) && self.player.is_paused() {
            let _ = self.player.play();
        }
    }

    /// Set the sleep timer, replacing any running one: fade out and pause `at` that Unix time in
    /// milliseconds, or with `end_of_track` when the playing track ends. Neither turns it off.
    pub async fn set_sleep_timer(self: &Arc<Self>, at: Option<u64>, end_of_track: bool) {
        // A guest's tracks end when the host's do, and the next one comes from there.
        let end_of_track = end_of_track && !self.lt.is_guest().await;
        let timer =
            if end_of_track { Some(SleepTimer::EndOfTrack) } else { at.map(SleepTimer::At) };
        let was = std::mem::replace(&mut *self.sleep_timer.lock().unwrap(), timer);
        let at_end = timer == Some(SleepTimer::EndOfTrack);
        if at_end != (was == Some(SleepTimer::EndOfTrack)) {
            let mut q = self.queue.lock().await;
            // Repeat one loops the file in mpv, so it would never end.
            let _ = self.player.set_loop_file(self.loops_file(q.repeat));
            if at_end {
                // Drop the primed next track, so mpv stops at the end of this one instead of
                // moving on by itself. Mid-crossfade the track fading in plays on: its end is the
                // one the timer waits for.
                if self.player.drop_next() {
                    q.lookahead_loaded = None;
                }
            } else {
                drop(q);
                let me = self.clone();
                let gen = self.generation.load(Ordering::SeqCst);
                crate::rt::spawn(async move { me.prime_lookahead(gen).await });
            }
        }
        if let Some(SleepTimer::At(at)) = timer {
            let me = self.clone();
            crate::rt::spawn(async move {
                let left = || at.saturating_sub(unix_ms());
                tokio::time::sleep(Duration::from_millis(left().saturating_sub(SLEEP_FADE_MS)))
                    .await;
                let mut ducked = false;
                while left() > 0 && *me.sleep_timer.lock().unwrap() == timer {
                    me.player.duck(sleep_gain(left()));
                    ducked = true;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                // Checked and cleared under one lock: a timer set just now is not this one's.
                let ours = {
                    let mut now = me.sleep_timer.lock().unwrap();
                    let ours = *now == timer;
                    if ours {
                        *now = None;
                    }
                    ours
                };
                if !ours {
                    // Put off or turned off while the music was going down: back up.
                    if ducked {
                        me.player.duck(1.);
                    }
                    return;
                }
                tracing::info!("sleep timer: pausing");
                // Paused for another app's sound (`apply_external_audio`): it stays paused after.
                me.auto_paused.store(false, Ordering::Relaxed);
                // Idle too: between two songs the next one is on its way, and loads paused.
                me.slept.store(me.generation.load(Ordering::SeqCst), Ordering::SeqCst);
                if !me.player.is_paused() {
                    let _ = me.player.pause();
                }
                me.player.duck(1.);
                me.emit_sleep_timer();
            });
        }
        self.emit_sleep_timer();
    }

    /// The sleep timer for the UI: `{ "endsAt": unix ms }`, `{ "endOfTrack": true }` or null.
    pub fn sleep_timer_json(&self) -> serde_json::Value {
        match *self.sleep_timer.lock().unwrap() {
            Some(SleepTimer::At(at)) => serde_json::json!({ "endsAt": at }),
            Some(SleepTimer::EndOfTrack) => serde_json::json!({ "endOfTrack": true }),
            None => serde_json::Value::Null,
        }
    }

    fn emit_sleep_timer(&self) {
        let _ = self.app.emit("sleep-timer", self.sleep_timer_json());
    }

    fn sleeps_at_track_end(&self) -> bool {
        *self.sleep_timer.lock().unwrap() == Some(SleepTimer::EndOfTrack)
    }

    /// Clear an "end of track" sleep timer, saying whether there was one.
    fn take_sleep_at_track_end(&self) -> bool {
        let mut timer = self.sleep_timer.lock().unwrap();
        if *timer != Some(SleepTimer::EndOfTrack) {
            return false;
        }
        *timer = None;
        true
    }

    /// Whether mpv should loop the playing file: repeat one, unless the sleep timer stops at its end.
    fn loops_file(&self, repeat: RepeatMode) -> bool {
        repeat == RepeatMode::One && !self.sleeps_at_track_end()
    }

    /// Apply the card layout from the settings tab (the `discord_rpc_config` blob). The presence
    /// thread re-pushes at once, so the tab's preview and the real card stay in step.
    pub fn set_discord_config(&self, json: &str) {
        if let Some(d) = &self.discord {
            d.set_config(crate::discord::RpcConfig::parse(Some(json)));
        }
    }

    /// The position of the audio being heard, read from mpv this instant, with the wall-clock time
    /// of the read (Unix ms): what the lyric editor stamps a tap with. The UI holds a position
    /// that is up to 250 ms old and arrived an unknown time ago; with this pair it works out where
    /// the song was at the keypress, `position - (atMs - keypress) × speed`, however long the
    /// command took to get here. `None` with nothing loaded, or while the bar shows another device.
    pub fn playback_clock(&self) -> Option<serde_json::Value> {
        if self.showing_remote() {
            return None;
        }
        let before = std::time::SystemTime::now();
        let position = self.player.clock()?;
        // The middle of the read, which takes microseconds unless mpv's core is busy.
        let at = before + before.elapsed().unwrap_or_default() / 2;
        let at_ms = at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64() * 1000.0;
        Some(serde_json::json!({
            "position": position,
            "atMs": at_ms,
            "speed": self.player.speed(),
            "paused": !self.is_playing.load(Ordering::Relaxed),
        }))
    }

    /// Latest mpv position (secs) — for OS scrubber updates + relative media-key seeks.
    pub fn current_position(&self) -> f64 {
        f64::from_bits(self.latest_position.load(Ordering::SeqCst))
    }

    /// Advance/rewind the queue (OS "next"/"previous" keys + the UI's skip buttons). `play_index`
    /// itself no-ops for guests.
    pub async fn next_in_queue(self: &std::sync::Arc<Self>) {
        if self.link_route(|_| Some(RemoteAction::Next)) {
            return;
        }
        if self.lt.guest_control(RemoteAction::Next).await {
            return;
        }
        self.next_in_queue_local().await;
    }

    /// [`Self::next_in_queue`] on this desktop's own queue, never sent to a linked device: for
    /// callers that mean the queue here, not whatever the player bar shows.
    async fn next_in_queue_local(self: &std::sync::Arc<Self>) {
        let i = {
            let q = self.queue.lock().await;
            // Manual next escapes a repeat-one loop (the next track then loops too), so treat One
            // as All here: with any repeat engaged the queue wraps instead of dead-ending.
            let repeat = if q.repeat == RepeatMode::One { RepeatMode::All } else { q.repeat };
            next_index(q.items.len(), q.current, repeat)
        };
        match i {
            Some(i) => self.play_index(i).await,
            // Repeat off at the tail. Autoplay tops the queue up asynchronously (on track start /
            // track end), so the continuation may simply not have landed yet — fetch it now rather
            // than leaving Skip a dead button. Still a no-op when autoplay is off, when the user is
            // a guest, or when the radio returns nothing: there genuinely is no next track then.
            None => {
                let gen = self.generation.load(Ordering::SeqCst);
                if self.extend_queue_radio(gen).await > 0 {
                    let next = self.queue.lock().await.current + 1;
                    self.play_index(next).await;
                }
            }
        }
    }

    /// Previous: rewind first, step back second (issue #187). Past the first few seconds of a
    /// track, Previous restarts it, the convention every other transport follows, so reaching the
    /// earlier track means pressing it again from the top. Guests fall through to `play_index`,
    /// which is where they get the host-only hint.
    pub async fn prev_in_queue(self: &std::sync::Arc<Self>) {
        if self.link_route(|_| Some(RemoteAction::Previous)) {
            return;
        }
        // The host's position decides between rewinding and stepping back.
        if self.lt.guest_control(RemoteAction::Previous).await {
            return;
        }
        if self.current_position() > PREV_REWIND_SECS && !self.lt.is_guest().await {
            let _ = self.user_seek(0.0).await;
            return;
        }
        // Nothing in front of the head of the queue, so the last thing actually played is in
        // whatever this queue replaced. Falls through to the restart below when there is none.
        if self.restore_prev_context().await {
            return;
        }
        let i = self.queue.lock().await.current.saturating_sub(1);
        self.play_index(i).await;
    }

    /// Previous at the head of a queue that replaced another one: put that one back, at the track
    /// and position it was left at. Returns whether it happened.
    ///
    /// Only from the head. Anywhere else Previous has a track of its own to step back to, and the
    /// queue panel shows that order, so stepping somewhere it doesn't show would be a surprise.
    ///
    /// Also the queue panel's "Back to …" line (`prev_track_title`), which is why this is public:
    /// that button isn't Previous, so it works however long the new track has been playing.
    pub async fn restore_prev_context(self: &std::sync::Arc<Self>) -> bool {
        if self.lt.is_guest().await {
            return false; // host-driven; the fall-through hits `play_index`, which says so
        }
        let prev = {
            let mut q = self.queue.lock().await;
            if q.current != 0 {
                return false;
            }
            match q.prev_context.take() {
                Some(prev) => prev,
                None => return false,
            }
        };
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (video_id, position) = self.queue.lock().await.restore_context(prev);
        // `start_current` consumes this, and only for this exact track.
        if position > 1.0 {
            *self.pending_seek.lock().unwrap() = Some((video_id, position));
        }
        // Until mpv ticks, `current_position` would still report the track we just left.
        self.latest_position.store(0f64.to_bits(), Ordering::SeqCst);
        if self.start_current(gen).await {
            self.prime_lookahead(gen).await;
        }
        true
    }

    /// Tell the UI the queue changed.
    ///
    /// A Tauri event is delivered by inlining its JSON into a JavaScript source string and
    /// `eval`ing it in every listening webview, so the payload is *parsed as source*: 2.6 MB and
    /// ~26 ms for a 5,000-track queue, twice over with the mini player open. The play pointer
    /// moving is by far the most common reason this is called and it does not need the rows at
    /// all, so when the track list is unchanged this sends a few hundred bytes instead. The UI
    /// keeps the array it already holds (`player.svelte.ts`, `onQueueIndex`).
    async fn emit_queue(&self) {
        let q = self.queue.lock().await;
        let fingerprint = queue_fingerprint(&q.items);
        let unchanged =
            self.last_queue_fingerprint.swap(fingerprint, Ordering::Relaxed) == fingerprint;
        let payload = if unchanged {
            serde_json::json!({
                "currentIndex": q.current,
                "shuffle": q.shows_shuffle(),
                "dynamic": q.dynamic,
                "repeat": q.repeat,
                "sourceName": &q.source_name,
                "sourceId": &q.source_id,
                "prevTrack": prev_track_title(&q),
                // The playing row, so `start_current`'s duration/artists backfill still reaches
                // the panel without shipping the other 4,999 rows to carry it.
                "current": q.items.get(q.current),
                "autoplay": self.autoplay_enabled(),
            })
        } else {
            serde_json::json!({
                "items": &q.items,
                "currentIndex": q.current,
                "shuffle": q.shows_shuffle(),
                "dynamic": q.dynamic,
                "repeat": q.repeat,
                "sourceName": &q.source_name,
                "sourceId": &q.source_id,
                "prevTrack": prev_track_title(&q),
                "autoplay": self.autoplay_enabled(),
            })
        };
        self.emit_own(if unchanged { "queue-index" } else { "queue-changed" }, payload);
        if let Some(m) = self.media.as_ref().filter(|_| !self.showing_remote()) {
            m.set_modes(q.shows_shuffle(), q.repeat);
        }
        if self.link.linked() {
            self.link.publish_status(link_status(&q, self.autoplay_enabled()));
        }
    }

    /// A pure tail append: ship the added rows, not the whole list.
    ///
    /// `emit_queue` sends every row whenever the fingerprint changed, and an autoplay top-up
    /// changes it every time. Since the list only grew at the end, the panel can push the new rows
    /// onto the array it already holds. `len` is what the queue is now, so a UI that missed an
    /// event can tell (its own length will not match) and re-sync with `get_queue` instead of
    /// drifting silently.
    async fn emit_queue_appended(&self, added: usize) {
        let q = self.queue.lock().await;
        let start = q.items.len().saturating_sub(added);
        let payload = serde_json::json!({
            "items": &q.items[start..],
            "len": q.items.len(),
            "currentIndex": q.current,
        });
        // Load-bearing: without it the next `emit_queue` thinks the rows are unchanged and sends a
        // `queue-index` for a list that grew, leaving the panel stale.
        self.last_queue_fingerprint.store(queue_fingerprint(&q.items), Ordering::Relaxed);
        self.emit_own("queue-appended", payload);
        if self.link.linked() {
            self.link.publish_status(link_status(&q, self.autoplay_enabled()));
        }
    }

    fn emit_error(&self, video_id: &str, message: &str) {
        tracing::error!(video_id, message, "playback error");
        let _ = self
            .app
            .emit("playback-error", serde_json::json!({ "videoId": video_id, "message": message }));
    }

    /// Guest tried a host-only playback action — explain instead of silently ignoring.
    fn emit_guest_hint(&self) {
        let _ = self.app.emit(
            "playback-notice",
            serde_json::json!({ "message": "The host controls playback. Click a song to add it to the session queue." }),
        );
    }

    /// A transient toast. Same channel as [`Self::emit_skip`], for messages that phrase themselves.
    fn emit_notice(&self, message: &str) {
        tracing::info!(message, "playback notice");
        let _ = self.app.emit("playback-notice", serde_json::json!({ "message": message }));
    }

    /// A track was auto-skipped because no client could resolve it — a transient toast, not the
    /// persistent error banner: the queue keeps playing, so this shouldn't read as a failure.
    /// `reason` is the parenthetical the toast shows. "unavailable" for anything YouTube simply
    /// would not serve; an upload gets its own, because the song is not gone, the session is.
    fn emit_skip(&self, title: &str, reason: &str) {
        tracing::warn!(title, reason, "skipping unplayable track");
        let _ = self.app.emit(
            "playback-notice",
            serde_json::json!({ "message": format!("Skipped ({reason}): {title}") }),
        );
    }

    pub async fn queue_snapshot(&self) -> serde_json::Value {
        if let Some(v) = self.link.remote_view().filter(|_| self.showing_remote()) {
            return remote_queue_json(&v);
        }
        let q = self.queue.lock().await;
        serde_json::json!({
            "items": &q.items,
            "currentIndex": q.current,
            "shuffle": q.shows_shuffle(),
            "dynamic": q.dynamic,
            "repeat": q.repeat,
            "sourceName": &q.source_name,
            "sourceId": &q.source_id,
            "prevTrack": prev_track_title(&q),
            "autoplay": self.autoplay_enabled(),
        })
    }

    /// A position tick from mpv. Once the current track passes the play threshold (context/01
    /// §registerPlayback) this counts the play locally (the On Repeat playlist) and fires the
    /// watch-history ping, latched to happen exactly once per play. The ping is additionally
    /// gated on the `enable_history` setting + being logged in. Best-effort (errors logged).
    /// Every tick also feeds the play's watch time, reported once the ping is out (#764).
    pub async fn on_position(&self, pos: f64) {
        let moved = pos - self.current_position();
        self.record_position(pos);
        self.hear(pos);
        let playing = self.is_playing.load(Ordering::Relaxed);
        // The first tick only says where the file starts, sound or not. One that moved on is heard.
        if playing && moved > 0.0 && moved < 1.0 && self.link_unheard.swap(false, Ordering::Relaxed)
        {
            self.link.publish_heard((pos * 1000.0) as i64);
        }
        let due = self.watch.lock().unwrap().tick(
            pos,
            playing,
            std::time::Instant::now(),
            self.player.volume(),
        );
        self.send_watchtime(due);
        // On a karaoke stream, the playhead must stay where it is written. Every seek lands here
        // (the bar, media keys, hotkeys, Listen Together), so this is the one check for all of them.
        if let Some(engine) = self.karaoke_engine() {
            if let Some(vid) = engine.playing_stream() {
                if !engine.stream_complete(&vid)
                    && engine.stream_ready_secs(&vid, pos) < 0.5
                    && engine.take_playing_stream(&vid)
                {
                    if let Some(me) = self.app.try_state() {
                        crate::rt::spawn(async move {
                            me.karaoke_stream_fallback(&vid).await;
                        });
                    }
                }
            }
        }
        self.skip_offtopic(pos).await;
        // Latched: nothing below can fire again for this play, so don't queue up behind the
        // queue mutex on every tick just to be told so. See `AppState::history_pinged`.
        if self.history_pinged.load(Ordering::Relaxed) {
            return;
        }
        let crossed = {
            let mut q = self.queue.lock().await;
            // What was jumped over was not heard: the music alone counts.
            let skipped = self.offtopic.lock().unwrap().skipped();
            // `swap` and not a store: the early-return above reads the flag outside the lock,
            // so the latch has to be the thing that decides, not the read. Latches even if the
            // ping below is missing or fails, so it is never retried.
            if pos - skipped >= history_threshold(q.duration - skipped)
                && !self.history_pinged.swap(true, Ordering::Relaxed)
            {
                // Taken, not cloned: a tracking block is good for one play, so a Repeat One loop
                // finds none here and fetches its own (#764).
                Some((q.playback_ping.take(), q.cpn.clone(), q.items.get(q.current).cloned()))
            } else {
                None
            }
        };
        let Some((ping, cpn, played)) = crossed else { return };
        if self.db.private_session() {
            return;
        }
        let video_id = played.as_ref().map(|i| i.video_id.clone());

        // Local play count (On Repeat, the stats page), on the same threshold. Deliberately not
        // gated on `enable_history` or sign-in: that setting is about registering plays with
        // YouTube, while this never leaves the machine and has to work signed out. Local files
        // count too; On Repeat leaves them out when it reads.
        // ponytail: resuming a restored track from past the threshold counts it a second time (the
        // watch-history ping has always done the same). One extra count per launch, for one song.
        // If it ever skews the stats, pass the `pending_seek` offset into the latch and skip the
        // record when the play didn't start near zero.
        // Not while a lyrics page holds the player (see `hear`).
        if let Some(item) = played.filter(|_| !self.crossfade_hold.load(Ordering::Relaxed)) {
            if let Ok(json) = serde_json::to_string(&item) {
                {
                    let mut l = self.listen.lock().unwrap();
                    l.row =
                        self.db.record_listen(&item.video_id, &json, now_secs(), l.heard as i64);
                    l.saved = l.heard;
                }
                // Linked devices that share history get it, and the play before it, now final.
                if self.link.linked() {
                    self.link.sync_play_counted();
                }
            }
        }

        if !self.history_enabled() || !self.it.is_logged_in() {
            return;
        }
        let Some(video_id) = video_id.filter(|v| !crate::local::is_local_song(v)) else { return };
        let Some(me) = self.app.try_state() else {
            return;
        };
        crate::rt::spawn(async move { me.register_play(&video_id, ping, &cpn).await });
    }

    /// Playback runs into a part of a music video that is not music ([`crate::offtopic`]): on past
    /// it, once. Like the listener's own seek to whoever follows this player, a room it hosts and
    /// linked devices. A guest's timeline is the host's, so a guest never does.
    async fn skip_offtopic(&self, pos: f64) {
        let due = self.offtopic.lock().unwrap().due(pos);
        // The lyric editor and /review need the whole song, talk included.
        let held = self.crossfade_hold.load(Ordering::Relaxed);
        if !due || held || !self.is_playing.load(Ordering::Relaxed) || self.lt.is_guest().await {
            return;
        }
        // mpv's own word for where it is: this tick can be the file's before.
        let Some(now) = self.player.clock() else { return };
        let (to, secs) = {
            let q = self.queue.lock().await;
            // The queue has left the file that still plays.
            let Some(item) = q.items.get(q.current).filter(|_| !self.current_loading()) else {
                return;
            };
            let secs = if q.duration > 0.0 { q.duration } else { row_secs(item) };
            (self.offtopic.lock().unwrap().skip(&item.video_id, now, secs), secs)
        };
        let Some(to) = to else { return };
        tracing::info!(from = now, to, "skipping a part that is not music");
        if let Err(e) = self.player.seek_on(to) {
            tracing::warn!(error = %e, "could not skip it");
            return;
        }
        self.latest_position.store(to.to_bits(), Ordering::SeqCst);
        // Half of the music is a scrobble: half of a video that is mostly talk is never heard.
        self.lastfm.set_duration(secs - self.offtopic.lock().unwrap().skipped());
        self.announce_seek(to).await;
    }

    /// The switch in Settings, for the track already playing.
    pub async fn offtopic_changed(&self) {
        let live = self.queue.lock().await.live;
        if let Some(item) = self.current_item().await.filter(|_| !self.player.is_idle()) {
            crate::offtopic::playing(self, &item, live);
        }
    }

    /// Register a play in watch history, then report its watch time from here on (#764).
    ///
    /// A tracking block is good for one play. The one that came with the stream is used once and
    /// dropped from the stream cache; a play with none (a Repeat One loop, a replay off the cache)
    /// fetches its own, as music.youtube.com does for every loop, so each replay gets its own
    /// `ei`/`plid` instead of folding into the first.
    // ponytail: the same video primed as its own lookahead (a one-song queue on repeat-all) is
    // resolved before this play's ping is spent, so it inherits the same block. Forget the ping at
    // resolve time instead if that ever matters.
    async fn register_play(&self, video_id: &str, ping: Option<PlaybackPing>, cpn: &str) {
        let ping = match ping {
            Some(p) => {
                self.db.forget_stream_ping(video_id);
                Some(p)
            }
            None => self.orchestrator.fresh_ping(video_id, &self.disabled_clients()).await,
        };
        // Started while that was fetched.
        if self.db.private_session() {
            return;
        }
        // Say so when there's nothing to ping. This used to be a silent `return`, which is why
        // issue #83 could only be diagnosed by reading the source: the play was dropped with no
        // trace anywhere. Anything above `debug` is noise on a working install, but the line
        // exists now.
        let Some(ping) = ping else {
            tracing::info!(
                "no watch-history ping for this play (no client returned a tracking URL)"
            );
            return;
        };
        // Ping as the client that was issued the URL, not always the metadata one.
        let Some(client) = self.clients.get(&ping.client).cloned() else {
            tracing::warn!(client = %ping.client, "watch-history ping: unknown client");
            return;
        };
        if let Err(e) = self.it.register_playback(&client, &ping.url, cpn, None).await {
            tracing::warn!(error = %e, "watch-history ping failed");
            return;
        }
        tracing::debug!(client = %ping.client, "watch-history ping sent");
        if let Some(url) = ping.watchtime_url {
            let mut w = self.watch.lock().unwrap();
            // Still this play: the ping can take long enough for the next one to have started.
            if w.cpn == cpn {
                w.arm(Target { url, client: ping.client }, std::time::Instant::now());
            }
        }
    }

    /// Send a watch-time report (#764), best-effort, as the client the URL was issued to.
    fn send_watchtime(&self, due: Option<crate::watchtime::Due>) {
        let Some(due) = due else { return };
        let Some(client) = self.clients.get(&due.target.client).cloned() else { return };
        let it = self.it.clone();
        crate::rt::spawn(async move {
            let r = &due.report;
            match it.report_watchtime(&client, &due.target.url, &due.cpn, r).await {
                Ok(()) => tracing::debug!(
                    stretches = ?r.stretches,
                    playing = r.next_in.is_some(),
                    last = r.last,
                    "watch time reported"
                ),
                Err(e) => tracing::debug!(error = %e, "watch-time report failed"),
            }
        });
    }

    /// Latest mpv-reported track duration (secs), feeding the history-ping threshold + OS scrubber.
    pub async fn on_duration(&self, secs: f64) {
        if secs.is_finite() && secs > 0.0 {
            // A file reports this once it is open, after the last position of the one before it.
            self.link_unheard.store(true, Ordering::Relaxed);
            self.queue.lock().await.duration = secs;
            let speed = self.player.speed();
            if let Some(m) = &self.media {
                m.set_duration(secs, speed);
            }
            if let Some(d) = &self.discord {
                d.set_duration(secs, speed);
            }
            self.lastfm.set_duration(secs);
        }
    }

    /// Watch-history ping enabled? Default on; only an explicit `"false"` disables it.
    fn history_enabled(&self) -> bool {
        self.db.get_setting("enable_history").map(|v| v != "false").unwrap_or(true)
    }

    /// Shuffle sticky across queues? Default off: turning shuffle on applies to the queue that's
    /// playing, and opening an album/playlist afterwards plays it in order (issue #117).
    fn sticky_shuffle(&self) -> bool {
        self.db.get_setting("sticky_shuffle").as_deref() == Some("true")
    }

    /// Shuffle mixes what was added with "Add to queue" into the playlist, instead of keeping it
    /// behind the playlist in its own order. Default off.
    fn shuffle_whole_queue(&self) -> bool {
        self.db.get_setting("shuffle_whole_queue").as_deref() == Some("true")
    }

    /// Autoplay enabled? Default on; only an explicit `"false"` disables it (mirrors
    /// `history_enabled`).
    fn autoplay_enabled(&self) -> bool {
        self.db.get_setting("autoplay").map(|v| v != "false").unwrap_or(true)
    }

    /// Reorder a radio page so the songs you heard lately come last. YouTube ranks a radio the same
    /// way every time it is asked for the same seed, so every radio on a song, and every autoplay
    /// after the same playlist, used to open on the same handful of tracks.
    fn freshen_radio(&self, items: &mut [SongItem]) {
        const RECENT: i64 = 30 * 24 * 3600;
        let heard = self.db.last_played(now_secs() - RECENT).into_iter().collect();
        freshen(items, &heard);
    }

    /// Lift the hold `play_song` put on the autoplay trigger while it hydrated a radio, unless a
    /// newer queue has taken it over in the meantime (its own `play_song` clears it).
    async fn end_hydration(&self, gen: u64) {
        let mut q = self.queue.lock().await;
        if q.hydrating == Some(gen) {
            q.hydrating = None;
        }
    }

    /// Extend the queue with radio continuation when it's nearly out (autoplay). Returns how many
    /// tracks were appended. Guards: setting on, repeat Off, not a guest, tail near (last two
    /// tracks), generation unchanged across the network call. Continuation matches where the queue
    /// came from: playlist/album radio (`radio_seed`) or song radio seeded from the last track.
    /// Dedupes against the entire current queue; caps at `AUTOPLAY_BATCH` per hop. When the radio
    /// returns nothing new, playback later stops exactly as pre-autoplay (no retry loop).
    async fn extend_queue_radio(self: &std::sync::Arc<Self>, gen: u64) -> usize {
        const AUTOPLAY_BATCH: usize = 20;
        if !self.autoplay_enabled() || self.lt.is_guest().await {
            return 0;
        }
        let (last_video, seed) = {
            let q = self.queue.lock().await;
            if q.hydrating == Some(gen) {
                // This queue's own `play_song` is already fetching its radio (#255). Keyed to the
                // generation: a marker left by a queue that has since been replaced (`play_index`
                // and the other load paths bump the generation without clearing it) must not stop
                // the new queue from topping itself up.
                return 0;
            }
            if q.repeat != RepeatMode::Off {
                return 0; // the queue never exhausts under repeat
            }
            if q.items.len().saturating_sub(q.current) > 2 {
                return 0; // tail not near yet
            }
            let Some(last) = q.items.last() else { return 0 };
            // Nothing to continue from when the queue ends on a local file: its path is not a
            // videoId, and a queue of local music is exactly the case that has to work offline.
            if q.radio_seed.is_none() && crate::local::is_local_song(&last.video_id) {
                return 0;
            }
            let seed = q.radio_seed.clone().unwrap_or_else(|| format!("RDAMVM{}", last.video_id));
            (last.video_id.clone(), seed)
        };
        let Some(client) = self.clients.get(innertube::METADATA_CLIENT) else { return 0 };
        // Snapshot → network → re-lock, same discipline as `prime_lookahead`; the generation check
        // between them is what makes it safe, and `absorb_radio` dedupes against the queue as it
        // is after the fetch, so whatever grew it meanwhile can't come back as a duplicate.
        let fresh = match self.it.next(client, Some(&last_video), Some(&seed)).await {
            Ok(next) => next.items,
            Err(e) => {
                tracing::warn!(error = %e, "autoplay radio fetch failed");
                return 0;
            }
        };
        let added = self.absorb_radio(fresh, gen, &seed, AUTOPLAY_BATCH).await;
        if added > 0 {
            return added;
        }
        // A radio window can come back entirely blocked. Re-requesting the same seed from the same
        // anchor returns the same page, so escalate the way `start_radio` does: a song radio on the
        // last track, which `fetch_radio` bounces through `automixPreviewVideoRenderer` into a
        // different mix. Once, only when the user actually blocks anyone, so an install that has
        // blocked nobody keeps today's exact behavior.
        if self.generation.load(Ordering::SeqCst) != gen {
            return 0; // user moved on; a second fetch would be thrown away too
        }
        if crate::blocked::list(&self.db).is_empty() {
            return 0;
        }
        let song_seed = format!("RDAMVM{last_video}");
        let Ok((fresh, seed)) = self.fetch_radio(Some(&last_video), &song_seed).await else {
            return 0;
        };
        self.absorb_radio(fresh, gen, &seed, AUTOPLAY_BATCH).await
    }

    /// Dynamic shuffle: line up more suggestions when the ones ahead are running low. One `/next`
    /// on the playlist's radio, anchored on the playing track; [`suggestion_anchor`] makes this a
    /// no-op for almost every track start, and a page with nothing new isn't asked for twice.
    /// Keyed to the queue (`epoch`), not the load: a skip within the queue doesn't void the page.
    async fn top_up_suggestions(self: &std::sync::Arc<Self>) {
        if self.lt.is_guest().await {
            return;
        }
        let Some(client) = self.clients.get(innertube::METADATA_CLIENT) else { return };
        let whole = self.shuffle_whole_queue();
        let (epoch, seed, anchor) = {
            let mut q = self.queue.lock().await;
            let epoch = q.epoch;
            let Some(anchor) = suggestion_anchor(&q, whole) else { return };
            let dry = q.suggest_dry.as_ref().is_some_and(|(e, a)| *e == epoch && *a == anchor);
            if dry || q.suggest_inflight == Some(epoch) {
                return;
            }
            let Some(seed) = q.radio_seed.clone() else { return };
            q.suggest_inflight = Some(epoch);
            (epoch, seed, anchor)
        };
        let page = match self.it.next(client, Some(&anchor), Some(&seed)).await {
            Ok(page) => Some(page),
            Err(e) => {
                // Not marked dry: the next track start asks again.
                tracing::warn!(error = %e, "dynamic shuffle: suggestion fetch failed");
                None
            }
        };
        let failed = page.is_none();
        let mut fresh = page.map(|p| p.items).unwrap_or_default();
        // Before the cap `interleave_suggestions` applies: songs you haven't heard lately first.
        self.freshen_radio(&mut fresh);
        // Joined a room while we fetched: the queue is the host's now.
        let guest = self.lt.is_guest().await;
        let added = {
            let mut q = self.queue.lock().await;
            if q.suggest_inflight == Some(epoch) {
                q.suggest_inflight = None;
            }
            if guest || q.epoch != epoch || !q.dynamic {
                return; // another queue, or switched off while we fetched
            }
            // The playlist's radio is mostly the playlist: drop what it already holds, including
            // the pages a background walk hasn't reached in `items` yet but has in the snapshot.
            let mut have: HashSet<String> = q
                .items
                .iter()
                .chain(q.shuffle_orig.iter().flatten())
                .map(|i| i.video_id.clone())
                .collect();
            fresh.retain(|i| have.insert(i.video_id.clone()));
            // Dry means the radio had nothing new, not that there was nowhere to put it: a page
            // walked in later can make room for the same answer.
            if fresh.is_empty() && !failed {
                q.suggest_dry = Some((epoch, anchor));
            }
            let next_id = |q: &QueueState| {
                let at = next_index(q.items.len(), q.current, q.repeat);
                (at, at.and_then(|i| q.items.get(i)).map(|i| i.video_id.clone()))
            };
            let (_, before) = next_id(&q);
            let pivot = q.suggestion_pivot();
            let added = interleave_suggestions(&mut q.items, pivot, fresh, whole);
            // The pivot keeps suggestions behind the next track, but at the end of a repeat-all
            // queue the next track is the wrap to the top, and a suggestion at the tail comes
            // first. mpv would otherwise play the primed wrap. Same check as `fill_playlist`.
            let (expected, after) = next_id(&q);
            if q.lookahead_loaded.is_some() && (q.lookahead_loaded != expected || before != after) {
                q.lookahead_loaded = None;
                let _ = self.player.clear_playlist();
            }
            added
        };
        if added > 0 {
            tracing::info!(added, seed = %seed, "dynamic shuffle lined up suggestions");
            self.emit_queue().await;
            self.persist_queue().await;
            self.lt_broadcast_queue().await;
            // A no-op when the primed track is still next.
            self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        }
    }

    /// Append a fetched radio page to the tail of the queue and run the bookkeeping that follows.
    /// Returns how many tracks landed. The generation check lives here because every caller was on
    /// the network right before it.
    async fn absorb_radio(
        self: &std::sync::Arc<Self>,
        mut fresh: Vec<SongItem>,
        gen: u64,
        seed: &str,
        cap: usize,
    ) -> usize {
        if self.generation.load(Ordering::SeqCst) != gen {
            return 0; // user moved on while we fetched
        }
        // Switched off while we fetched: `autoplay_changed` has already cleared the tail, and
        // appending now would put back the tracks the switch just took away.
        if !self.autoplay_enabled() {
            return 0;
        }
        // Before the cap: the batch that lands is the songs you haven't heard, when there are any.
        self.freshen_radio(&mut fresh);
        let (added, trimmed) = {
            let mut q = self.queue.lock().await;
            // Again under the lock: a clear may have landed while `freshen_radio` ran.
            if self.generation.load(Ordering::SeqCst) != gen {
                return 0;
            }
            // Against the queue as it is *now*, not a snapshot from before the fetch: a playlist
            // fill, a guest add or `play_song`'s own hydration can all have appended something
            // while we were on the network, and dropping a stale set on top of it duplicates.
            let existing: HashSet<String> = q.items.iter().map(|i| i.video_id.clone()).collect();
            let added = merge_radio(&mut q.items, fresh, existing, cap);
            // Not while shuffle is on: `shuffle_orig` is a parallel clone of the list and rebasing
            // both consistently is a bigger change than this one. Deliberate, see plan 039.
            let trimmed = if added > 0 && q.shuffle_orig.is_none() {
                let cur = q.current;
                let dropped = trim_played(&mut q.items, cur, KEEP_PLAYED);
                if dropped > 0 {
                    q.current -= dropped;
                    // Only ever set to `current` or `current + 1`, so this never underflows.
                    q.lookahead_loaded = q.lookahead_loaded.map(|i| i.saturating_sub(dropped));
                }
                dropped
            } else {
                0
            };
            (added, trimmed)
        };
        if added > 0 {
            tracing::info!(added, trimmed, seed = %seed, "autoplay extended the queue");
            if trimmed == 0 {
                self.emit_queue_appended(added).await;
            } else {
                self.emit_queue().await; // the front moved, so indices shifted: send the truth
            }
            self.persist_queue().await;
            self.lt_broadcast_queue().await;
            // Appending at the tail never touches a primed lookahead slot; this covers the
            // "current was last, nothing was primed" case.
            self.prime_lookahead(gen).await;
        }
        added
    }

    /// Persist the queue so a restart can restore it losslessly (context/11 §state). Called
    /// whenever the queue changes or advances.
    ///
    /// The blob is 526 bytes per track (measured), so a 5,000-track queue is a ~2.6 MB
    /// synchronous write, and the advance path calls this on every single track. On an advance
    /// the rows are identical and only the pointer moved, so that case writes ~40 bytes to
    /// `queue_index` instead. `queue_index` is written every time, blob or not, and carries the
    /// fingerprint of the rows it was true for, so `restore_queue` can tell a fresher pointer from
    /// one left over from a different item list.
    async fn persist_queue(&self) {
        let (index_json, blob) = {
            let q = self.queue.lock().await;
            let fingerprint = queue_fingerprint(&q.items);
            let index_json = serde_json::json!({
                "current": q.current,
                "repeat": q.repeat,
                // Which item list these numbers were true for. `queue_json` and `queue_index` are
                // two separate writes, so a kill between them, or two `persist_queue` calls
                // landing out of order, can pair a pointer with rows it was never valid for.
                // `restore_queue` checks this before trusting any of it.
                "fp": fingerprint.to_string(),
            })
            .to_string();
            let persist_fp = persist_fingerprint(&q);
            let changed =
                self.last_persisted_fingerprint.swap(persist_fp, Ordering::Relaxed) != persist_fp;
            let blob = changed.then(|| {
                serde_json::json!({
                    "items": &q.items,
                    "current": q.current,
                    "repeat": q.repeat,
                    "shuffleOrig": &q.shuffle_orig,
                    "dynamic": q.dynamic,
                    "radioSeed": &q.radio_seed,
                    "sourceName": &q.source_name,
                    "sourceId": &q.source_id,
                    "radio": q.radio,
                })
                .to_string()
            });
            (index_json, blob)
        };
        if let Some(blob) = blob {
            self.db.set_setting("queue_json", &blob);
        }
        self.db.set_setting("queue_index", &index_json);
    }

    /// Restore the last session's queue on startup — paused, not autoplaying (context/11). The
    /// saved position is applied when the user first hits play (see `start_current`). Emits
    /// `queue-changed` + `now-playing` so the UI shows the restored track.
    pub async fn restore_queue(self: &std::sync::Arc<Self>) {
        let Some(json) = self.db.get_setting("queue_json") else { return };
        let Ok(saved) = serde_json::from_str::<serde_json::Value>(&json) else { return };
        let items: Vec<SongItem> = saved
            .get("items")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        if items.is_empty() {
            return;
        }
        let mut current = (saved.get("current").and_then(|v| v.as_u64()).unwrap_or(0) as usize)
            .min(items.len() - 1);
        // Shuffle/repeat ride the same blob; read tolerantly — old blobs lack them.
        let mut repeat: RepeatMode = saved
            .get("repeat")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let shuffle_orig: Option<Vec<SongItem>> =
            saved.get("shuffleOrig").and_then(|v| serde_json::from_value(v.clone()).ok()).flatten();
        let radio_seed: Option<String> =
            saved.get("radioSeed").and_then(|v| v.as_str()).map(str::to_owned);
        let source_name: Option<String> =
            saved.get("sourceName").and_then(|v| v.as_str()).map(str::to_owned);
        let source_id: Option<String> =
            saved.get("sourceId").and_then(|v| v.as_str()).map(str::to_owned);
        let radio = saved.get("radio").and_then(|v| v.as_bool()).unwrap_or(false);
        let dynamic = shuffle_orig.is_some()
            && saved.get("dynamic").and_then(|v| v.as_bool()).unwrap_or(false);
        // `queue_index` is rewritten on every persist while `queue_json` is only rewritten when
        // the rows change, so on an advance it is the fresher of the two. But the two are separate
        // writes: a kill between them, or two `persist_queue` calls landing out of order (a
        // background playlist fill racing a track advance), can leave a `queue_index` on disk that
        // was computed against a different item list than the one in `queue_json` now. Trusting it
        // blindly would pair a pointer with rows it was never valid for and `.min(items.len() - 1)`
        // would turn that into a plausible-looking wrong track instead of anything visible. The
        // `fp` stamp is what the index was true for; only apply it when it still matches what we
        // just parsed. A mismatch (or a database written before the stamp existed) falls back to
        // the blob's own current/repeat, which is exactly today's behaviour.
        let items_fp = queue_fingerprint(&items).to_string();
        if let Some(idx) = self
            .db
            .get_setting("queue_index")
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .filter(|idx| idx.get("fp").and_then(|v| v.as_str()) == Some(items_fp.as_str()))
        {
            if let Some(c) = idx.get("current").and_then(|v| v.as_u64()) {
                current = (c as usize).min(items.len() - 1);
            }
            if let Some(r) = idx.get("repeat").and_then(|v| serde_json::from_value(v.clone()).ok())
            {
                repeat = r;
            }
        }
        let live = self.db.get_setting("live_video").as_deref() == Some(&items[current].video_id);
        let pos = self.db.get_setting("queue_position").and_then(|s| s.parse::<f64>().ok());
        // A broadcast resumes at its live edge, so its saved position means nothing.
        if let Some(p) = pos.filter(|p| *p > 0.0 && !live) {
            *self.pending_seek.lock().unwrap() = Some((items[current].video_id.clone(), p));
            // Also what the seekbar shows, and what an exit before the first play saves back.
            // Left at 0, quitting without pressing play overwrote the saved position (#502).
            self.latest_position.store(p.to_bits(), Ordering::SeqCst);
        }
        {
            let mut q = self.queue.lock().await;
            q.current = current;
            q.items = items;
            q.repeat = repeat;
            q.shuffle_orig = shuffle_orig;
            q.dynamic = dynamic;
            q.radio_seed = radio_seed;
            q.source_name = source_name;
            q.source_id = source_id;
            q.radio = radio;
            q.live = live;
        }
        if self.loops_file(repeat) {
            let _ = self.player.set_loop_file(true);
        }
        if let Some(item) = self.current_item().await {
            self.announce_waiting(&item, live);
            // The stored rating is as old as the database: a like made on another device since
            // has never been seen here (issue #93).
            self.refresh_from_next(&item.video_id, self.generation.load(Ordering::SeqCst));
        }
        self.emit_queue().await;
    }

    /// Show `item` as the current track with nothing playing: Play loads it.
    fn announce_waiting(&self, item: &SongItem, live: bool) {
        // Declare the paused state *first*: mpv reports `pause: false` while idle at boot, so a
        // track announced before this would briefly look like it was playing (and put a presence
        // card up for a song nobody started).
        self.media_set_playing(false);
        self.emit_now_playing(item, "restored", live);
        self.emit_own("playback-state", "paused");
        // mpv has nothing loaded until play, so it reports neither: the bar gets the saved
        // position and the row's own length from here.
        self.emit_own("position", serde_json::json!({ "position": self.current_position() }));
        self.emit_own("duration", serde_json::json!({ "duration": row_secs(item) }));
    }

    /// Starts the restored queue when playback on startup is enabled.
    ///
    /// Called after [`Self::restore_queue`]. Guests in a Listen Together room leave playback to the
    /// host, and an already active player must not be started a second time.
    pub async fn play_on_start(self: &std::sync::Arc<Self>) {
        let enabled = || self.db.get_setting("play_on_start").as_deref() == Some("true");
        if !enabled() {
            return;
        }
        let Some(item) = self.current_item().await else { return };
        UI_MOUNTED.notified().await;
        // Login launches can run before Wi-Fi or DNS is ready (#483); a local file needs no
        // network. The other checks come after the wait: in that minute the user can start
        // something, join a room as a guest or turn this off.
        if !crate::local::is_local_song(&item.video_id) && !crate::http::wait_for_network().await {
            return;
        }
        // A linked phone already playing keeps the music; routed, this index would land on its queue.
        if !enabled() || !self.player.is_idle() || self.showing_remote() || self.lt.is_guest().await
        {
            return;
        }
        let current = self.queue.lock().await.current;
        self.play_index(current).await;
    }

    /// Throttled position persistence for resume-on-restart. Records the latest position always
    /// (for a precise flush on pause) and writes it to the DB at most every 5s.
    fn record_position(&self, pos: f64) {
        self.latest_position.store(pos.to_bits(), Ordering::SeqCst);
        let now = now_secs() as u64;
        if now.saturating_sub(self.last_pos_persist.load(Ordering::Relaxed)) >= 5 {
            self.last_pos_persist.store(now, Ordering::Relaxed);
            self.db.set_setting("queue_position", &pos.to_string());
        }
        // Never ask mpv anything here: this runs on the event pump, and `mpv_get_property` is
        // synchronous on mpv's core lock. `is_playing` is kept current by `PlayerEvent::Playing`,
        // which mpv now pushes (it derives from `idle-active`, not just `pause`). A tick is NOT
        // proof of playback (mpv also fires `time-pos` on seeks while paused).
        let speed = self.player.speed();
        if let Some(m) = &self.media {
            let playing = self.is_playing.load(Ordering::Relaxed);
            let mut last = self.last_media_state.lock().unwrap();
            if last.is_none_or(|l| l.due(playing, pos)) {
                *last = Some(MediaPush::new(playing, pos, speed));
                drop(last);
                m.set_playback(playing, pos, speed);
            }
        }
        // Discord and Last.fm (~1s), throttled separately from the DB write. Discord not to redraw
        // its bar (it runs its own clock off the timestamps we pushed) but so it can notice a seek
        // and re-push.
        if now.saturating_sub(self.last_media_push.load(Ordering::Relaxed)) >= 1 {
            self.last_media_push.store(now, Ordering::Relaxed);
            if let Some(d) = &self.discord {
                d.set_position(pos, speed);
            }
            self.lastfm.set_position(pos);
        }
    }

    /// Repeat-one started the track over (#518): a new play, so the local play count, the
    /// watch-history ping and the scrobble each fire again. mpv's `loop-file` sends no end-file,
    /// so nothing else resets them, and the whole loop used to count once. The duration is kept:
    /// it is the same file, and mpv won't report it again.
    pub async fn on_looped(&self) {
        let duration = {
            let mut q = self.queue.lock().await;
            self.new_play(&mut q);
            q.duration
        };
        // The linked devices are told, or they stay at the end of the song. A Listen Together
        // room is not: its guests loop too (`lt_apply_modes`).
        self.link.publish_heard(0);
        if let Some(item) = self.current_item().await {
            self.lastfm.set_track(&item);
            self.lastfm.set_duration(duration);
        }
    }

    /// Flush the latest known position to the DB immediately (e.g. on pause), and the time heard
    /// of the play it belongs to.
    pub fn flush_position(&self) {
        let pos = f64::from_bits(self.latest_position.load(Ordering::SeqCst));
        self.db.set_setting("queue_position", &pos.to_string());
        self.save_listen(&mut self.listen.lock().unwrap());
        let due = self.watch.lock().unwrap().pause(std::time::Instant::now(), self.player.volume());
        self.send_watchtime(due);
    }

    /// Credit the time since the last position tick to the play being heard (#396). mpv ticks
    /// several times a second while audio plays, so any other move is not listening: a jump back
    /// (a seek, the next file starting), a jump forward of seconds (a seek), or a tick while paused
    /// (a seek while paused). Written to the play's row every 30 s heard, so a crash loses at most
    /// that; pause and exit write it at once (`flush_position`).
    fn hear(&self, pos: f64) {
        let mut l = self.listen.lock().unwrap();
        if let Some(last) = l.last_pos {
            let step = pos - last;
            // The lyric editor and /review loop lines over and over: that is work, not listening.
            if step > 0.0
                && step < 2.0
                && self.is_playing.load(Ordering::Relaxed)
                && !self.crossfade_hold.load(Ordering::Relaxed)
            {
                l.heard += step;
            }
        }
        l.last_pos = Some(pos);
        if l.heard - l.saved >= 30.0 {
            self.save_listen(&mut l);
        }
    }

    fn save_listen(&self, l: &mut Listen) {
        if let Some(row) = l.row.filter(|_| l.heard > l.saved) {
            self.db.set_listen_secs(row, l.heard as i64);
            l.saved = l.heard;
        }
    }

    /// A fresh play starts (a new track, or Repeat One starting this one over): a new `cpn`, the
    /// history latch and the listen count reset, and the play before it closes its watch time.
    fn new_play(&self, q: &mut QueueState) {
        q.cpn = innertube::generate_cpn();
        self.history_pinged.store(false, Ordering::Relaxed);
        self.offtopic.lock().unwrap().new_play();
        self.end_listen();
        let now = std::time::Instant::now();
        let old =
            std::mem::replace(&mut *self.watch.lock().unwrap(), Watch::new(q.cpn.clone(), now));
        self.send_watchtime(old.close(now, self.player.volume()));
    }

    /// A new track starts: settle the play before it and count this one from zero.
    fn end_listen(&self) {
        let mut l = self.listen.lock().unwrap();
        self.save_listen(&mut l);
        *l = Listen::default();
    }

    /// Clear both cache tiers (settings "Clear caches"): the SQLite URL cache + mpv's on-disk
    /// audio bytes. Best-effort on the files — the current track may re-buffer. context/14.
    pub fn clear_caches(&self) {
        self.db.clear_stream_cache();
        // The stored PoToken is a cache too, and "clear caches" is where someone goes when
        // playback has started behaving oddly. Dropping it costs one BotGuard bootstrap.
        self.db.delete_setting("potoken_session");
        if let Ok(entries) = std::fs::read_dir(&self.cache_dir) {
            for e in entries.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    // --- Listen Together (context/19) --------------------------------------------------------

    /// Apply one sync command from the connection (the bridge task drives this). Guest playback +
    /// host seeding. See `crate::listentogether`.
    pub async fn apply_sync(self: &std::sync::Arc<Self>, cmd: SyncCommand) {
        // Membership has already changed. Finish any earlier effect request, restore the shared
        // clock, then seed/apply playback. Later non-1x commands recheck membership under the lock.
        if let Err(error) = self.reset_tempo(false).await {
            let _ = self.player.pause();
            self.emit_error("", &format!("Could not restore shared playback tempo: {error}"));
            return;
        }
        match cmd {
            SyncCommand::HostSeed => {
                self.apply_crossfade().await;
                self.lt_host_seed().await;
                self.lt_sync_soon();
            }
            // Role already flipped; nothing to undo. Not always a *leave*: a promotion to host
            // sends one too, which is why `apply_crossfade` re-reads the role instead of
            // assuming this means the room is over.
            SyncCommand::Release => {
                let left = !self.lt.in_room().await;
                {
                    let mut q = self.queue.lock().await;
                    q.room_shuffle = false;
                    q.room_rows = false;
                    // A promoted guest keeps the room's repeat, which it plays on with.
                    if let Some(own) = q.own_repeat.take().filter(|_| left) {
                        q.repeat = own;
                        let _ = self.player.set_loop_file(self.loops_file(own));
                    }
                }
                self.emit_queue().await;
                // Guests never prime, so whoever stops being one (promoted, or out of the room)
                // has no gapless next track, and a new host's first track change would otherwise
                // be a reload with a gap. A crossfade flip already primes; priming again here
                // would run two at once (`resolve` has no in flight dedupe).
                if !self.apply_crossfade().await {
                    self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
                }
                // A new host's shuffle and repeat, which the guests still show as the last one's.
                if self.lt.is_host().await {
                    self.lt_broadcast_queue().await;
                }
            }
            SyncCommand::ApplyState(state) => {
                self.apply_crossfade().await;
                self.lt_apply_state(state).await
            }
            SyncCommand::ChangeTrack { track: Some(track), queue } => {
                self.lt_open(track, queue).await
            }
            // The host moved to something we can't play (a local file). Carrying on with the last
            // song would put us out of step with the room, so wait for the next one.
            SyncCommand::ChangeTrack { track: None, queue } => {
                let _ = self.player.pause();
                self.lt_mirror_queue(queue).await;
            }
            SyncCommand::Align => self.lt_align(),
            SyncCommand::SyncQueue { queue } => self.lt_mirror_queue(queue).await,
            SyncCommand::Modes { shuffle, repeat } => self.lt_apply_modes(shuffle, &repeat).await,
            SyncCommand::GuestAdd { track } => self.lt_enqueue_track(track).await,
            SyncCommand::GuestControl(action) => self.lt_guest_control(action).await,
        }
        self.lt_keep_step().await;
    }

    /// Guest: apply a full room-state snapshot (join / reconnect / re-sync). If the current track is
    /// already loaded, just correct the position + play state (no reload blip); otherwise load it.
    async fn lt_apply_state(&self, state: listen_protocol::RoomState) {
        self.lt_apply_modes(state.shuffle, &state.repeat).await;
        let Some(track) = state.current_track else {
            // The host isn't playing anything yet. Whatever the guest had on would otherwise keep
            // going, with every transport control locked while they're in the room.
            let _ = self.player.pause();
            return;
        };
        self.lt_open(track, state.queue).await;
    }

    /// Guest: be on the room's song where the room is. One already open stays open, as when
    /// somebody comes in and the host says again what it plays.
    async fn lt_open(&self, track: Track, upcoming: Vec<Track>) {
        let mut again = false;
        let open = {
            let mut q = self.queue.lock().await;
            let open = q.items.get(q.current).is_some_and(|i| i.video_id == track.id)
                // A song of the room's that would not load is in the queue, but not in the player.
                && (!q.room_rows || self.lt_loaded.lock().unwrap().as_deref() == Some(&track.id))
                && !self.current_loading()
                && !self.player.is_idle();
            if open {
                if !std::mem::replace(&mut q.room_rows, true) {
                    let own = q.current;
                    q.items.drain(..own);
                    q.current = 0;
                    // The next song of the user's own queue is not what follows here, whether the
                    // player has it already or it is still on its way.
                    self.generation.fetch_add(1, Ordering::SeqCst);
                    if q.leave_own_context() {
                        let _ = self.player.clear_playlist();
                    }
                } else {
                    let room = self.lt.room_at();
                    again = room.is_some_and(|(room, _)| starts_over(room, self.heard_ms()));
                }
            }
            open
        };
        if open {
            if again {
                self.on_looped().await;
            }
            *self.lt_loaded.lock().unwrap() = Some(track.id);
            self.lt_align();
            self.lt_mirror_queue(upcoming).await;
        } else {
            self.lt_load(track, upcoming).await;
        }
    }

    /// Ask where the room is once more, in a moment: the clock is only as good as the message that
    /// got here fastest, and by then the first few pings have timed the way.
    fn lt_sync_soon(&self) {
        let lt = self.lt.clone();
        crate::rt::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            lt.request_sync().await;
        });
    }

    /// Guest: go where the room is, now.
    fn lt_align(&self) {
        let Some((room, playing)) = self.lt.room_at() else { return };
        let off = (room - self.heard_ms()).abs();
        let to = {
            let mut follow = self.lt_follow.lock().unwrap();
            follow.moved();
            if !playing {
                follow.rest();
                // Nobody hears a jump while it is paused.
                (off > 30.0).then_some(room)
            } else {
                let there = self.player.buffered_to().is_some_and(|to| room < to * 1000.0);
                let how = if there { Move::Seek } else { Move::Load };
                (off >= JUMP).then(|| follow.aim(how, room))
            }
        };
        self.player.nudge(1.0);
        if !playing {
            let _ = self.player.pause();
        }
        if let Some(to) = to {
            let _ = self.player.seek(to / 1000.0);
        }
        if playing {
            let _ = self.player.play();
        }
    }

    /// The position being heard, in ms.
    fn heard_ms(&self) -> f64 {
        self.player.clock().unwrap_or_else(|| self.current_position()).max(0.0) * 1000.0
    }

    /// While in a room: a guest's player stays with it, and a host's room stays with the host's
    /// player. Runs from the first sync to the end of the room.
    async fn lt_keep_step(self: &Arc<Self>) {
        if !self.lt.in_room().await || self.lt_stepping.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        crate::rt::spawn(async move {
            loop {
                let mut host = None;
                while me.lt.in_room().await {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    if me.lt.is_host().await {
                        me.player.nudge(1.0);
                        host = me.lt_lead(host).await;
                    } else {
                        me.lt_step().await;
                    }
                }
                me.lt_follow.lock().unwrap().rest();
                me.player.nudge(1.0);
                me.lt_stepping.store(false, Ordering::SeqCst);
                // Out of one room and into the next in between: this one goes on.
                if !me.lt.in_room().await || me.lt_stepping.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        });
    }

    /// Guest: one look at how far off the room this player is ([`Follow`]).
    async fn lt_step(&self) {
        let room = self.lt.room_at().filter(|(_, playing)| *playing).map(|(at, _)| at);
        let song = self.lt.room_track().await;
        let end = {
            let q = self.queue.lock().await;
            // A broadcast has no place of its own to be at.
            if q.live || q.duration <= 0.0 {
                0.0
            } else {
                q.duration * 1000.0
            }
        };
        // The host is about to say what comes next, or that it goes round again.
        let room = room.filter(|at| at + 500.0 < end).filter(|_| {
            song.is_some()
                && song == *self.lt_loaded.lock().unwrap()
                && self.is_playing.load(Ordering::Relaxed)
        });
        let (act, rate) = {
            let mut follow = self.lt_follow.lock().unwrap();
            let act = match (room, self.player.clock()) {
                (Some(room), Some(here)) => {
                    let ready = self.player.buffered_to().unwrap_or(f64::INFINITY);
                    follow.tick(std::time::Instant::now(), here * 1000.0, ready * 1000.0, room)
                }
                _ => {
                    follow.rest();
                    Act::Stay
                }
            };
            (act, follow.rate())
        };
        self.player.nudge(rate);
        if let Act::Seek(to) = act {
            let _ = self.player.seek(to / 1000.0);
        }
    }

    /// Host: a song takes a moment to be heard and a connection can stall, so the room is told
    /// where this player really is once that settles. `last`: how far off it was a look ago.
    async fn lt_lead(&self, last: Option<f64>) -> Option<f64> {
        let (room, playing) = self.lt.room_at()?;
        if !playing || !self.is_playing.load(Ordering::Relaxed) {
            return None;
        }
        let here = self.player.clock()? * 1000.0;
        let off = here - room;
        if off.abs() > 12.0 && last.is_some_and(|l| (l - off).abs() < 5.0) {
            self.lt.broadcast_playback(Playback::at(PlaybackKind::Seek, here as i64)).await;
            return None;
        }
        Some(off)
    }

    /// Guest: load a host-chosen track where the room is, and mirror the queue.
    async fn lt_load(&self, track: Track, upcoming: Vec<Track>) {
        *self.lt_loaded.lock().unwrap() = None;
        // Bump the generation so any in-flight local resolve discards itself.
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut q = self.queue.lock().await;
            let current = q.current;
            let mut items = std::mem::take(&mut q.items);
            if !std::mem::replace(&mut q.room_rows, true) {
                items.clear();
            }
            room_history(&mut items, current, &track.id, &upcoming);
            q.current = items.len();
            items.push(track_to_song(&track));
            items.extend(upcoming.iter().map(track_to_song));
            q.items = items;
            q.leave_own_context();
            // Once per play, like `seek_to`: a new track gets its own retry, the reload that is
            // the retry (same track) doesn't get another.
            if q.retried.as_deref() != Some(track.id.as_str()) {
                q.retried = None;
            }
            if q.starved.as_ref().is_some_and(|(id, _)| *id != track.id) {
                q.starved = None;
            }
        }
        // A Listen Together track is the host's; `Track` carries no upload flag and a guest could
        // not stream someone else's upload anyway.
        let data = match self.resolve(&track.id, false, track.duration_ms / 1000).await {
            Ok(d) => d,
            Err(e) => {
                self.emit_error(&track.id, &e.to_string());
                return;
            }
        };
        if self.generation.load(Ordering::SeqCst) != gen {
            return; // superseded by a newer sync
        }
        // The host went on while this one resolved: the command for that is next in line.
        if self.lt.room_track().await.as_ref() != Some(&track.id) {
            return;
        }
        let Some((room, playing)) = self.lt.room_at() else { return };
        // The load lands where the room will be once it is heard (`start=`), so there is no blip
        // of audio at 0 and no lost post-load seek (see `Player::load`).
        let target = {
            let mut follow = self.lt_follow.lock().unwrap();
            if playing {
                follow.aim(Move::Load, room)
            } else {
                room
            }
        };
        self.player.nudge(1.0);
        let pos = target / 1000.0;
        let stream_url = mpv_stream_url(&data);
        if let Err(e) = self.player.load(
            &stream_url,
            &data.headers,
            self.track_gain(data.loudness_db),
            (pos > 0.05).then_some(pos),
            data.live,
        ) {
            self.emit_error(&track.id, &e.to_string());
            return;
        }
        let _ = if playing { self.player.play() } else { self.player.pause() };
        *self.lt_loaded.lock().unwrap() = Some(track.id.clone());
        {
            let mut q = self.queue.lock().await;
            q.current_loudness_db = data.loudness_db;
            // What `on_track_failed` reads to evict and retry, and what the error toast names.
            q.current_client = Some(data.stream_client.clone());
            // Fresh play → fresh history state, as in `start_current`. Without it a guest's latch
            // stayed set after the first host track, so later ones were never counted and the
            // first one's `listens` row soaked up the whole session (#396), and the watch-history
            // ping went out with the last local track's ping. After the load, not before: the old
            // track plays on through the resolve and that time is still its own.
            q.playback_ping = data.playback_ping.clone();
            self.new_play(&mut q);
            q.duration = 0.0;
            q.live = data.live;
            // The wire row carries neither flag, so this guest's own `/player` reply sets them, as
            // `start_current` does: the music video and the podcast controls (#500).
            let cur = q.current;
            if let Some(qi) = q.items.get_mut(cur).filter(|qi| qi.video_id == track.id) {
                backfill_metadata(
                    qi,
                    data.duration.as_deref(),
                    data.artists.as_deref(),
                    data.is_video,
                    data.is_episode,
                    data.thumbnail.as_deref(),
                );
            }
        }
        if let Some(item) = self.current_item().await {
            self.emit_now_playing(&item, "listen-together", data.live);
            // `&self` here, and the attach outlives it: the managed Arc is the same state.
            if let Some(st) = self.app.try_state() {
                st.attach_video(&item.video_id, item.is_video, &stream_url);
            }
        }
        if !playing {
            self.emit_own("playback-state", "paused");
        }
        self.emit_queue().await;
        if playing {
            self.lt_sync_soon();
        }
        // A guest may still be the device link's player: what it plays is published there (the
        // Listen Together half of this no-ops for a guest).
        self.lt_broadcast_current_track(target as i64, playing).await;
        // Resolve the host's next track now, into the URL cache, so its ChangeTrack only has to
        // load it. A guest never primes (the host decides what is next), so without this every
        // track change waited on a full resolve, a gap of a second or more the host doesn't have.
        if let (Some(next), Some(st)) = (upcoming.first(), self.app.try_state()) {
            let (id, secs) = (next.id.clone(), next.duration_ms / 1000);
            crate::rt::spawn(async move {
                if st.generation.load(Ordering::SeqCst) == gen {
                    let _ = st.resolve(&id, false, secs).await;
                }
            });
        }
    }

    /// Broadcast the current track + upcoming queue as a ChangeTrack: to the device link (through
    /// its send rule) and, when hosting, to the Listen Together room.
    async fn lt_broadcast_current_track(&self, position_ms: i64, playing: bool) {
        let lt_host = self.lt.is_host().await;
        if !lt_host && !self.link.linked() {
            return;
        }
        let Some(mut p) = self.current_change_track(position_ms, playing).await else { return };
        if self.link.publish(p.clone()) == Publish::Sent {
            self.link_publish_volume();
            self.link_publish_status().await;
        }
        if lt_host {
            self.lt_stamp_modes(&mut p).await;
            self.lt.broadcast_playback(p).await;
        }
    }

    /// The current track and up to [`SENT_AHEAD`] upcoming ones as a ChangeTrack.
    async fn current_change_track(&self, position_ms: i64, playing: bool) -> Option<Playback> {
        let q = self.queue.lock().await;
        let cur = q.items.get(q.current)?;
        let mut p = Playback::at(PlaybackKind::ChangeTrack, position_ms);
        let mut track = song_to_track(cur);
        // A row from a card or autoplay can lack a length that mpv already knows.
        if track.duration_ms == 0 && q.duration > 0.0 {
            track.duration_ms = (q.duration * 1000.0) as i64;
        }
        p.track = Some(track);
        p.queue =
            Some(q.items.iter().skip(q.current + 1).take(SENT_AHEAD).map(song_to_track).collect());
        p.playing = playing;
        Some(p)
    }

    /// Device link: publish through the send rule. A resume on a device that isn't the player
    /// becomes a takeover, a ChangeTrack built from what we are playing.
    async fn link_publish(&self, p: Playback) {
        if self.link.publish(p.clone()) == Publish::Takeover {
            if let Some(ct) = self.current_change_track(p.position_ms, true).await {
                self.link.publish(ct);
                self.link_publish_volume();
                self.link_publish_status().await;
            }
        }
    }

    /// Our queue for the other devices' player views. The session sends it only while we are the
    /// player, and only when it changed.
    async fn link_publish_status(&self) {
        if self.link.linked() {
            self.link
                .publish_status(link_status(&*self.queue.lock().await, self.autoplay_enabled()));
        }
    }

    /// A row named by a remote: `index` in our whole queue, unless the queue moved since the
    /// remote looked and another row holds `id` now. Then the nearest row with `id`, if any.
    async fn link_row(&self, index: usize, id: &str) -> Option<usize> {
        let q = self.queue.lock().await;
        let at = |i: usize| q.items.get(i).map(|s| s.video_id.as_str());
        // A local file crosses the wire without its id: only its place names it.
        if at(index).is_some_and(|v| v == id || (id.is_empty() && crate::local::is_local_song(v))) {
            return Some(index);
        }
        (!id.is_empty()).then(|| q.items.iter().position(|s| s.video_id == id)).flatten()
    }

    /// The remote's volume slider starts from what the player last said.
    fn link_publish_volume(&self) {
        let mut v = Playback::new(PlaybackKind::SetVolume);
        v.volume = self.player.volume() as f64 / 100.0;
        self.link.publish(v);
    }

    /// Put the user's crossfade setting on the player, unless we are in a Listen Together room or
    /// a lyrics page holds it off.
    ///
    /// Crossfading is two decks overlapping; the sync protocol carries one track and one position,
    /// so there is no way to tell a guest that a transition is under way. A host who fades sends
    /// its `ChangeTrack` when the *overlap* starts (`crates/player`'s `start_crossfade`), which is
    /// up to ten seconds before that track stops being audible here, so everyone else's song
    /// changes while the host is still hearing the last one. Suspend it for the length of the room
    /// and put the setting back on the way out; nothing in the database is touched.
    ///
    /// The lyric editor and /review suspend it the same way, through [`Self::crossfade_hold`]
    /// (#694): a fade starts the next song in the last seconds, where the last lines are.
    ///
    /// Every writer of the player's crossfade routes through here (startup is the exception: no
    /// room or page can exist yet), or turning the setting on from Settings mid-room would put the
    /// fade straight back. Per `Player::set_crossfade`, this takes effect from the next transition.
    ///
    /// One apply at a time ([`Self::crossfade_apply`]), with the inputs read inside that turn, so
    /// a hold, a release and a room change landing together cannot leave a stale value last. The
    /// mode itself only changes under the queue lock, together with forgetting the primed track:
    /// `on_track_ended` and `enqueue_lookahead` read it under that lock, so neither ever sees the
    /// new mode with a lookahead primed for the old one. Never call this with the queue lock held.
    /// Lock order: `crossfade_apply`, then `lt.inner` (released again), then `queue`.
    ///
    /// Returns true when crossfading turned on or off, in which case a re-prime is already on its
    /// way (spawned: callers don't wait on a resolve).
    pub async fn apply_crossfade(self: &Arc<Self>) -> bool {
        let _turn = self.crossfade_apply.lock().await;
        let held = self.crossfade_hold.load(Ordering::SeqCst) || self.lt.in_room().await;
        let secs = if held { None } else { saved_crossfade(&self.db) };
        // On a flip, the next track was primed (or refused) for the other mode. Turning it off
        // drops the idle deck's preload while `lookahead_loaded` still names that track, so at
        // EOF `on_track_ended` takes it as primed and trusts `is_idle()`, which can still read
        // false right at EOF: nothing loads, and the new title sits over a silent player. Turning
        // it on leaves an mpv append where a preload belongs (no fade), or nothing at all where
        // `can_enqueue` refused the append (#802). Forget it and prime again in the new mode, the
        // way the karaoke model switch does.
        let gen = {
            let mut q = self.queue.lock().await;
            if !self.player.set_crossfade(secs) {
                return false;
            }
            if q.forget_lookahead() {
                let _ = self.player.clear_playlist();
            }
            self.generation.load(Ordering::SeqCst)
        };
        let me = self.clone();
        crate::rt::spawn(async move { me.prime_lookahead(gen).await });
        true
    }

    /// The "Keep albums continuous" switch moved: the next song was primed for the other way.
    pub async fn albums_joined_changed(self: &Arc<Self>) {
        let gen = {
            let mut q = self.queue.lock().await;
            if q.forget_lookahead() {
                let _ = self.player.clear_playlist();
            }
            self.generation.load(Ordering::SeqCst)
        };
        self.prime_lookahead(gen).await;
    }

    /// The lyric editor's or /review's hold on crossfade (#694). Session only.
    pub async fn set_crossfade_hold(self: &Arc<Self>, on: bool) {
        self.crossfade_hold.store(on, Ordering::SeqCst);
        self.friends.hold(on);
        self.apply_crossfade().await;
    }

    /// Drop the hold when the main webview starts a new document. A full reload (devtools, a Vite
    /// full reload) runs none of the page's Svelte cleanup, so its release never comes. The store
    /// is synchronous, so a hold the new document sends later wins.
    pub fn drop_crossfade_hold(self: &Arc<Self>) {
        if self.crossfade_hold.swap(false, Ordering::SeqCst) {
            self.friends.hold(false);
            let me = self.clone();
            crate::rt::spawn(async move { me.apply_crossfade().await });
        }
    }

    /// Host: seed a freshly-created room with whatever we're currently playing.
    async fn lt_host_seed(&self) {
        let position_ms = self.heard_ms() as i64;
        // `is_idle` only says whether a file is loaded — it's still false while paused, so seeding
        // from it would tell guests to play a song the host has paused.
        let playing = self.is_playing.load(Ordering::Relaxed);
        self.lt_broadcast_current_track(position_ms, playing).await;
    }

    /// Broadcast play/pause with the live position. Called on a pause press (the pump's `Paused`
    /// arm) and when the queue runs out, never on a track change. Goes to the device link, and to
    /// the Listen Together room when hosting.
    pub async fn lt_on_play_state(&self, playing: bool) {
        let lt_host = self.lt.is_host().await;
        if !lt_host && !self.link.linked() {
            return;
        }
        let pos_ms = self.heard_ms() as i64;
        let p = if playing {
            let mut p = Playback::at(PlaybackKind::Play, pos_ms);
            p.playing = true;
            p
        } else {
            Playback::at(PlaybackKind::Pause, pos_ms)
        };
        self.link_publish(p.clone()).await;
        if lt_host {
            self.lt.broadcast_playback(p).await;
        }
    }

    /// User seek from the UI. Broadcast for the host; a guest's goes to the host when the room
    /// lets guests control it, and is dropped otherwise.
    pub async fn user_seek(&self, position: f64) -> Result<(), String> {
        let position_ms = (position.max(0.0) * 1000.0) as i64;
        if self.link_route(|_| Some(RemoteAction::Seek { position_ms })) {
            *self.remote_hold.lock().unwrap() =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1500));
            let _ = self.app.emit("position", serde_json::json!({ "position": position.max(0.0) }));
            return Ok(());
        }
        if self.lt.is_guest().await {
            // The host controls the timeline. A room that lets guests seek gets it at once here
            // too, so the bar doesn't jump back while the host's broadcast is on its way; that
            // broadcast then finds this player already there (`SyncCommand::Align`).
            if self.lt.guest_control(RemoteAction::Seek { position_ms }).await
                && !self.player.is_idle()
            {
                self.lt.expect_at(position_ms);
                self.player.seek(position).map_err(|e| e.to_string())?;
                self.latest_position.store(position.to_bits(), Ordering::SeqCst);
            }
            return Ok(());
        }
        if self.player.is_idle() {
            // Nothing loaded to seek, as with a track restored at launch: move where it will
            // start instead, which an exit before play also saves (#502).
            if let Some(item) = self.current_item().await {
                *self.pending_seek.lock().unwrap() = Some((item.video_id, position));
                self.latest_position.store(position.to_bits(), Ordering::SeqCst);
            }
            return Ok(());
        }
        self.offtopic.lock().unwrap().went_to(position);
        self.player.seek(position).map_err(|e| e.to_string())?;
        self.announce_seek(position).await;
        Ok(())
    }

    /// Tell who follows this player, linked devices and a room it hosts, that it moved.
    async fn announce_seek(&self, position: f64) {
        let p = Playback::at(PlaybackKind::Seek, (position * 1000.0) as i64);
        self.link.publish(p.clone());
        if self.lt.is_host().await {
            self.lt.broadcast_playback(p).await;
        }
    }

    /// The shuffle button: off, shuffle, dynamic shuffle, off again. Dynamic is skipped where the
    /// queue has no playlist radio to draw suggestions from ([`QueueState::dynamic_allowed`]).
    /// For another linked device it is on and off only (`SetShuffle`), though its status shows
    /// dynamic. A guest's goes to the host as on or off, like the link's, when the room allows
    /// it, else the host-only hint.
    pub async fn toggle_shuffle(self: &std::sync::Arc<Self>) {
        if self.link_route(|v| {
            Some(RemoteAction::SetShuffle { on: !v.status.as_ref().is_some_and(|s| s.shuffle) })
        }) {
            return;
        }
        self.change_shuffle(|cur, dynamic_allowed| match cur {
            Shuffle::Off => Shuffle::On,
            Shuffle::On if dynamic_allowed => Shuffle::Dynamic,
            Shuffle::On | Shuffle::Dynamic => Shuffle::Off,
        })
        .await;
    }

    /// Set a shuffle mode outright (the page shuffle menu). Dynamic where the queue has nothing to
    /// draw on falls back to plain shuffle. Another linked device gets on or off (`SetShuffle`).
    pub async fn set_shuffle_mode(self: &std::sync::Arc<Self>, mode: Shuffle) {
        if self.link_route(|_| Some(RemoteAction::SetShuffle { on: mode != Shuffle::Off })) {
            return;
        }
        self.change_shuffle(|_, dynamic_allowed| match mode {
            Shuffle::Dynamic if !dynamic_allowed => Shuffle::On,
            mode => mode,
        })
        .await;
    }

    /// Shuffle on or off from the system's media controls (#871), for the device they show.
    pub async fn system_shuffle(self: &std::sync::Arc<Self>, on: bool) {
        if !self.link_route(|_| Some(RemoteAction::SetShuffle { on })) {
            self.switch_shuffle(on).await;
        }
    }

    /// Shuffle on or off for this desktop's own queue, asked from outside the app, whose button
    /// has two states: on leaves dynamic as it is, off ends both.
    async fn switch_shuffle(self: &std::sync::Arc<Self>, on: bool) {
        self.change_shuffle(|cur, _| match (on, cur) {
            (false, _) => Shuffle::Off,
            (true, Shuffle::Off) => Shuffle::On,
            (true, cur) => cur,
        })
        .await;
    }

    /// Set shuffle to what `next` picks from the current mode, read and written under one queue
    /// lock (a held hotkey fires several of these at once, same as `update_repeat`). Off restores
    /// the snapshot, keeping the playing track, minus anything the shuffle already played (see
    /// [`unshuffled`]).
    /// ponytail: OFF restores from the snapshot: tracks added while shuffled are dropped from the
    /// restored order (still playing/played fine; snapshot semantics).
    async fn change_shuffle(
        self: &std::sync::Arc<Self>,
        next: impl FnOnce(Shuffle, bool) -> Shuffle,
    ) {
        if self.lt.is_guest().await {
            // To the host when the room allows it (#603); the button follows its broadcast.
            let shown =
                if self.queue.lock().await.room_shuffle { Shuffle::On } else { Shuffle::Off };
            let on = next(shown, false) != Shuffle::Off;
            if !self.lt.guest_control(RemoteAction::SetShuffle { on }).await {
                self.emit_guest_hint();
            }
            return;
        }
        let whole = self.shuffle_whole_queue();
        let dynamic = {
            let mut q = self.queue.lock().await;
            let from = q.shuffle_mode();
            let to = next(from, q.dynamic_allowed());
            if !q.set_shuffle(to, whole) {
                return;
            }
            // The primed lookahead almost certainly points at the wrong song now: drop it (cheap;
            // re-primed below). Except on to dynamic, which moves nothing: the suggestions go in
            // behind the primed track.
            let moved = !(from == Shuffle::On && to == Shuffle::Dynamic);
            if moved && q.lookahead_loaded.take().is_some() {
                let _ = self.player.clear_playlist();
            }
            q.dynamic
        };
        if dynamic {
            // Off the caller's path: the button answers now and the suggestions land a round
            // trip later.
            let me = self.clone();
            crate::rt::spawn(async move { me.top_up_suggestions().await });
        }
        self.emit_queue().await;
        self.persist_queue().await;
        let gen = self.generation.load(Ordering::SeqCst);
        self.prime_lookahead(gen).await;
        // Un-shuffling can leave nothing upcoming — a full shuffled pass through an album drops
        // every heard track from the restored order. Autoplay's own triggers only fire on track
        // start / track end, so without this the queue panel shows no continuation (and the gapless
        // lookahead has nothing to prime) until the current song runs out. No-op unless the tail is
        // actually near.
        self.extend_queue_radio(gen).await;
        self.lt_broadcast_queue().await;
    }

    /// Set the repeat mode. Repeat-one is enforced by mpv's `loop-file` (seamless, no end-file
    /// event); all/off live in the queue-advance logic (`next_index`). A guest's goes to the host
    /// when the room allows it, else the host-only hint.
    pub async fn set_repeat(self: &std::sync::Arc<Self>, mode: RepeatMode) {
        if self.link_route(|_| {
            let mode = serde_json::to_value(mode).ok()?.as_str()?.to_string();
            Some(RemoteAction::SetRepeat { mode })
        }) {
            return;
        }
        self.update_repeat(|_| mode).await;
    }

    /// Advance repeat mode Off -> All -> One -> Off. Every button and key goes through here: one
    /// that sent the mode after the one it last drew lost the second of two quick presses.
    pub async fn cycle_repeat(self: &std::sync::Arc<Self>) {
        if self.link_route(|v| {
            let now = v.status.as_ref().map(|s| s.repeat.clone().into()).unwrap_or_default();
            let now: RepeatMode = serde_json::from_value(now).unwrap_or_default();
            let mode = serde_json::to_value(now.next()).ok()?.as_str()?.to_string();
            Some(RemoteAction::SetRepeat { mode })
        }) {
            return;
        }
        self.update_repeat(RepeatMode::next).await;
    }

    /// The new mode and mpv's `loop-file` are written under one queue lock: a held hotkey fires
    /// several of these at once, and splitting the read from the write lost presses or left mpv
    /// looping a mode the queue no longer had.
    async fn update_repeat(
        self: &std::sync::Arc<Self>,
        next: impl FnOnce(RepeatMode) -> RepeatMode,
    ) {
        if self.lt.is_guest().await {
            // To the host when the room allows it (#603); the button follows its broadcast.
            let mode = next(self.queue.lock().await.repeat);
            let mode = serde_json::to_value(mode).ok().and_then(|v| v.as_str().map(str::to_string));
            let sent = match mode {
                Some(mode) => self.lt.guest_control(RemoteAction::SetRepeat { mode }).await,
                None => false,
            };
            if !sent {
                self.emit_guest_hint();
            }
            return;
        }
        {
            let mut q = self.queue.lock().await;
            q.repeat = next(q.repeat);
            let _ = self.player.set_loop_file(self.loops_file(q.repeat));
        }
        self.emit_queue().await; // carries the new repeat state to the UI
        self.persist_queue().await;
        // Repeat-all newly on while playing the last track: the wrap target needs priming.
        self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        if self.lt.is_host().await {
            self.lt_broadcast_queue().await; // carries it to the guests' buttons
        }
    }

    /// "Play next" from a ⋯ menu: the tracks land at the "up next" boundary — right after the
    /// current song, behind any earlier manual adds (FIFO) — never buried at the end. `from` is
    /// the album/playlist they came from, for the queue panel's block heading.
    pub async fn play_next(
        self: &std::sync::Arc<Self>,
        items: Vec<SongItem>,
        from: Option<String>,
    ) {
        self.enqueue(items, true, from, None).await;
    }

    /// "Add to queue": the tracks go at the tail of the queue, behind the playing album or playlist
    /// and ahead of autoplay (see [`enqueue_at`]). `rest` of a long playlist is walked in the
    /// background instead of adding only page one.
    pub async fn add_to_queue(
        self: &std::sync::Arc<Self>,
        items: Vec<SongItem>,
        from: Option<String>,
        rest: Option<Rest>,
    ) {
        self.enqueue(items, false, from, rest).await;
    }

    /// Play `song` at once without giving up the queue (a link opened while something plays): it
    /// goes in right behind the playing track and is jumped to, `start` seconds in, so what was
    /// coming up follows it and Previous goes back.
    ///
    /// For this computer's own queue only: a guest has none, and the device link has no action for
    /// it, so the window offers neither of them this.
    pub async fn play_now(self: &std::sync::Arc<Self>, song: SongItem, start: Option<f64>) {
        if self.showing_remote() {
            return;
        }
        if self.lt.is_guest().await {
            self.emit_guest_hint();
            return;
        }
        let dedupe = self.db.get_setting("prevent_duplicates").as_deref() == Some("true");
        let at = self.queue.lock().await.cut_in(song, dedupe);
        self.play_index_at(at, start).await; // emits + persists + primes on its way
        self.lt_broadcast_queue().await;
    }

    /// Shared body of "Play next" / "Add to queue". In a session, guests route through the host
    /// (suggest → auto-approve) and the host tags the add with their own name so the room sees who
    /// added it.
    async fn enqueue(
        self: &std::sync::Arc<Self>,
        items: Vec<SongItem>,
        next: bool,
        from: Option<String>,
        rest: Option<Rest>,
    ) {
        if items.is_empty() {
            return;
        }
        if self.link_route(|_| {
            let (tracks, _) = remote_list(&items, None);
            let from = from.clone();
            (!tracks.is_empty()).then(|| {
                if next {
                    RemoteAction::PlayNext { tracks, from }
                } else {
                    RemoteAction::AddToQueue { tracks, from }
                }
            })
        }) {
            return;
        }
        if self.lt.is_guest().await {
            // A guest owns no queue: every track goes to the host as its own suggestion, in order.
            for item in items {
                self.lt.suggest(song_to_track(&item)).await;
            }
            return;
        }
        let items = match self.lt.is_host().await {
            false => items,
            true => {
                let by = self.lt.my_username().await.unwrap_or_else(|| "Host".into());
                items
                    .into_iter()
                    .map(|mut i| {
                        i.queued_by = Some(by.clone());
                        i
                    })
                    .collect()
            }
        };
        self.insert_queued(items, next, from.clone()).await;
        if let Some(rest) = rest {
            // After `insert_queued`: an add to an empty queue starts playback, which bumps the
            // generation the walk primes under.
            let gen = self.generation.load(Ordering::SeqCst);
            let epoch = self.queue.lock().await.epoch;
            let me = self.clone();
            tokio::spawn(
                async move { me.fill_playlist(epoch, gen, rest, Fill::Queued(from)).await },
            );
        }
    }

    /// Host: add a session track to the real queue at the session boundary. Thin wrapper over
    /// `insert_queued` (the `Track` wire shape drops the nav ids solo adds keep).
    pub async fn lt_enqueue_track(self: &std::sync::Arc<Self>, track: Track) {
        self.insert_queued(vec![track_to_song(&track)], true, None).await;
    }

    /// Splice a block of manually-queued tracks into the queue, then emit/persist/re-prime and (as
    /// host) broadcast. Shared by "Play next", "Add to queue" and approved guest suggestions.
    ///
    /// `next` ("Play next") marks them `queued` and puts them right behind the playing track,
    /// behind any earlier Play next ([`guest_insert_index`]). "Add to queue" marks them
    /// `queued_end` and puts them at the tail ([`enqueue_at`]). `from` names the album/playlist
    /// they came from, which keeps a walked playlist's later pages with their block.
    async fn insert_queued(
        self: &std::sync::Arc<Self>,
        mut items: Vec<SongItem>,
        next: bool,
        from: Option<String>,
    ) {
        if items.is_empty() {
            return;
        }
        for item in &mut items {
            item.queued = next;
            item.queued_end = !next;
            item.queued_from = from.clone();
            // Queued by hand, so it is the user's: switching Autoplay off leaves it be.
            item.autoplay = false;
        }
        let dedupe = self.db.get_setting("prevent_duplicates").as_deref() == Some("true");
        let was_empty = {
            let mut q = self.queue.lock().await;
            let was_empty = q.items.is_empty();
            let before = q.items.get(q.current + 1).map(|i| i.video_id.clone());
            // `at` is computed after, so a copy removed from before the playing track doesn't push
            // the insert one slot too far.
            let ids: HashSet<&str> = items.iter().map(|i| i.video_id.as_str()).collect();
            let removed = q.drop_copies(&ids, dedupe);
            let at = if next { guest_insert_index(&q.items, q.current) } else { enqueue_at(&q) };
            // The snapshot takes the new tracks too, or turning shuffle off would delete them. It
            // takes them in their real order: that's what un-shuffle restores.
            if let Some(orig) = q.shuffle_orig.as_mut() {
                orig.extend(items.iter().cloned());
                // Shuffle is on, so a block added from an album/playlist joins it right away
                // rather than waiting for the next toggle (same rule as `shuffle_upcoming`: the
                // block keeps its place, its own tracks get randomized).
                if from.is_some() {
                    use rand::seq::SliceRandom;
                    items.shuffle(&mut rand::thread_rng());
                }
            }
            if !next && q.shuffle_orig.is_some() && self.shuffle_whole_queue() {
                // Shuffling the whole queue: an add made while shuffled lands somewhere random in
                // the mix, between the Play next tracks and autoplay, like the rest of it.
                use rand::Rng;
                let lo = guest_insert_index(&q.items, q.current);
                for item in items {
                    let hi = enqueue_at(&q).max(lo);
                    let to = rand::thread_rng().gen_range(lo..=hi);
                    q.items.insert(to, item);
                }
            } else {
                q.items.splice(at..at, items);
            }
            // Drop the primed lookahead when what plays next moved (an append past the tail
            // retargets a primed repeat-all wrap from index 0 to the new item) or when a different
            // song now sits in the primed slot — otherwise the gapless advance plays the wrong one.
            let expected = next_index(q.items.len(), q.current, q.repeat);
            let after = q.items.get(q.current + 1).map(|i| i.video_id.clone());
            // `removed`: the removals renumbered the queue, so the recorded index no longer means
            // what it did. Cheaper to drop it and let the re-prime below sort it out.
            if q.lookahead_loaded.is_some()
                && (removed || q.lookahead_loaded != expected || before != after)
            {
                q.lookahead_loaded = None;
                let _ = self.player.clear_playlist();
            }
            was_empty
        };
        // Nothing was playing and nothing was queued: an add is the whole queue, so start it —
        // otherwise the tracks sit there paused and the click looks like it did nothing.
        if was_empty {
            self.play_index(0).await; // emits + persists + primes on its way
            self.lt_broadcast_queue().await;
            return;
        }
        self.emit_queue().await;
        self.persist_queue().await;
        // Re-prime: replaces a dropped stale lookahead, and covers the insert-after-last case
        // (no lookahead existed because nothing was next). No-op when still primed correctly.
        self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        self.lt_broadcast_queue().await;
    }

    /// Remove an upcoming track from the queue (host's ✕ on guest adds; also plain local queue
    /// editing outside a session). The currently playing index can't be removed; a guest's
    /// removal goes to the host when the room lets guests control it, and is dropped otherwise.
    pub async fn remove_from_queue(self: &std::sync::Arc<Self>, index: usize) {
        if self.link_route(|v| {
            remote_row(v, index).map(|(index, id)| RemoteAction::Remove { index, id })
        }) {
            return;
        }
        if let Some((index, id)) = self.lt_wire_row(index).await.filter(|(i, _)| *i > 0) {
            if self.lt.guest_control(RemoteAction::Remove { index, id }).await {
                return;
            }
        }
        self.remove_from_queue_local(index).await;
    }

    /// Take several rows out at once (the queue panel's selection), each named by its place and its
    /// song: a row the queue moved under the click stays rather than another one going. The playing
    /// row stays too. A linked phone or a room's host gets one [`RemoteAction::Remove`] a row.
    pub async fn remove_many_from_queue(self: &std::sync::Arc<Self>, rows: Vec<(usize, String)>) {
        let rows: BTreeMap<usize, String> = rows.into_iter().collect();
        // The last first: a row taken out leaves the places before it as they were.
        if self.link_route(|v| {
            for (&i, id) in rows.iter().rev() {
                if let Some((index, id)) = remote_row(v, i).filter(|(_, now)| now == id) {
                    self.link.remote(RemoteAction::Remove { index, id }, None);
                }
            }
            None
        }) {
            return;
        }
        if self.lt.is_guest().await {
            for (&i, id) in rows.iter().rev() {
                let row = self.lt_wire_row(i).await.filter(|(n, now)| *n > 0 && now == id);
                if let Some((index, id)) = row {
                    self.lt.guest_control(RemoteAction::Remove { index, id }).await;
                }
            }
        }
        self.remove_rows_local(|i, song| rows.get(&i) == Some(&song.video_id)).await;
    }

    /// [`Self::remove_from_queue`] on this desktop's own queue, never sent to a linked device. A
    /// failed lookahead and a blocked artist name a row here; routed, the index would land on
    /// whatever row of the phone's queue has it.
    async fn remove_from_queue_local(self: &std::sync::Arc<Self>, index: usize) {
        self.remove_rows_local(|i, _| i == index).await;
    }

    /// The rows `pick` names leave this desktop's own queue, in one change. A guest's is the
    /// host's from the playing track on: only what has played is theirs to clear.
    async fn remove_rows_local(
        self: &std::sync::Arc<Self>,
        pick: impl Fn(usize, &SongItem) -> bool,
    ) {
        let guest = self.lt.is_guest().await;
        let stale_lookahead = {
            let mut q = self.queue.lock().await;
            let own = if guest { q.current } else { q.items.len() };
            let Some(stale) = q.remove_rows(|i, s| i < own && pick(i, s)) else { return };
            if stale {
                // mpv holds a removed song as the gapless next: drop it.
                let _ = self.player.clear_playlist();
            }
            stale
        };
        self.emit_queue().await;
        self.persist_queue().await;
        if stale_lookahead {
            self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        }
        self.lt_broadcast_queue().await;
    }

    /// Drop a freshly blocked artist out of the live queue, and skip off them if they are what is
    /// playing. Only upcoming tracks: history stays, because rewriting what you already heard is a
    /// lie, and `remove_from_queue` refuses `current` anyway.
    pub async fn purge_blocked(self: &std::sync::Arc<Self>, bl: &BlockList) -> usize {
        if bl.is_empty() {
            return 0;
        }
        let (upcoming, playing_blocked) = {
            let q = self.queue.lock().await;
            let upcoming: Vec<usize> = q.items[q.current.min(q.items.len())..]
                .iter()
                .enumerate()
                .filter(|(off, item)| *off > 0 && bl.blocks_song(item))
                .map(|(off, _)| q.current + off)
                .collect();
            (upcoming, q.items.get(q.current).is_some_and(|i| bl.blocks_song(i)))
        };
        self.remove_rows_local(|i, song| upcoming.contains(&i) && bl.blocks_song(song)).await;
        // After the purge, so the skip cannot land on another blocked track.
        if playing_blocked && !self.player.is_idle() {
            // A guest's skip would be the whole room's (#603); theirs only stops here.
            if !self.lt.is_guest().await {
                self.next_in_queue_local().await;
            }
            // The purge can empty the tail: with repeat off and autoplay dead there is nothing to
            // advance into, and `next_in_queue` leaves the blocked track playing. Pausing is the
            // honest end of a queue that now holds nobody the user still wants to hear.
            let stuck = {
                let q = self.queue.lock().await;
                q.items.get(q.current).is_some_and(|i| bl.blocks_song(i))
            };
            if stuck {
                let _ = self.player.pause();
            }
        }
        if !upcoming.is_empty() || playing_blocked {
            tracing::info!(
                removed = upcoming.len(),
                skipped = playing_blocked,
                "purged a blocked artist from the queue"
            );
        }
        upcoming.len()
    }

    /// Drag-to-reorder in the queue panel: take the track at `from` and drop it at `to`. Only
    /// upcoming tracks move, and only among themselves — the playing track and the history stay
    /// where they are (both indices are clamped past `current`). A guest's goes to the host when
    /// the room lets guests control it.
    ///
    /// ponytail: the other markers stay. A playlist track dragged in among the manual adds is still
    /// a playlist track, so Clear queue leaves it. Adopt-the-block-you-land-in only if that reads
    /// wrong in practice.
    pub async fn move_in_queue(self: &std::sync::Arc<Self>, from: usize, to: usize) {
        if self.link_route(|v| {
            let offset = v.status.as_ref()?.offset;
            Some(RemoteAction::Move { from: offset + from, to: offset + to })
        }) {
            return;
        }
        if self.lt.is_guest().await {
            let current = self.queue.lock().await.current;
            if let (Some(from), Some(to)) =
                (from.checked_sub(current).filter(|&i| i > 0), to.checked_sub(current))
            {
                self.lt.guest_control(RemoteAction::Move { from, to }).await;
            }
            return;
        }
        self.move_rows_local(|_| vec![(from, to)]).await;
    }

    /// Take several upcoming rows and put them, in their order, in front of the row at `slot` (the
    /// queue panel's selection: a ticked row dragged, or Play next). A linked phone or a room's
    /// host gets them as one [`RemoteAction::Move`] each.
    pub async fn move_many_in_queue(self: &std::sync::Arc<Self>, rows: Vec<usize>, slot: usize) {
        if self.showing_remote() || self.lt.is_guest().await {
            for (from, to) in move_steps(rows, slot).into_iter().filter(|(from, to)| from != to) {
                self.move_in_queue(from, to).await;
            }
            return;
        }
        self.move_rows_local(|q| q.steps_to(rows, slot)).await;
    }

    /// Move rows of this desktop's own queue ([`QueueState::move_rows`]), in one change.
    async fn move_rows_local(
        self: &std::sync::Arc<Self>,
        steps: impl FnOnce(&QueueState) -> Vec<(usize, usize)>,
    ) {
        let stale_lookahead = {
            let mut q = self.queue.lock().await;
            let steps = steps(&q);
            if steps.iter().all(|(from, to)| from == to) {
                return;
            }
            let first = q.current + 1;
            let before = q.items.get(first).map(|i| i.video_id.clone());
            if !q.move_rows(&steps) {
                return;
            }
            // Only what plays *next* can invalidate the primed gapless slot; a move deeper in the
            // queue leaves it alone rather than paying for a re-resolve on every drag.
            let expected = next_index(q.items.len(), q.current, q.repeat);
            let stale = q.lookahead_loaded.is_some()
                && (q.lookahead_loaded != expected
                    || before != q.items.get(first).map(|i| i.video_id.clone()));
            if stale {
                q.lookahead_loaded = None;
                let _ = self.player.clear_playlist();
            }
            stale
        };
        self.emit_queue().await;
        self.persist_queue().await;
        if stale_lookahead {
            self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        }
        self.lt_broadcast_queue().await;
    }

    /// Remove every upcoming track the user queued by hand, both "Play next" and "Add to queue"
    /// (the panel's Clear queue). Played/playing items and the playlist context stay.
    pub async fn clear_queued(self: &std::sync::Arc<Self>) {
        if self.link_route(|_| Some(RemoteAction::ClearQueued)) {
            return;
        }
        self.drop_upcoming(|item| item.queued || item.queued_end).await;
    }

    /// The panel's "Clear entire queue": playback stops and every track goes, the played and the
    /// playing one too, so nothing is current, as at a first launch. The cleared queue is kept as
    /// the context Back to restores, so a slip is one click to undo. Guests own no queue, and a
    /// linked phone has no such action to receive.
    // shortcut: the OS media widget keeps the last track's title, shown paused; add a clear to
    // `media.rs` if a stale title there is reported.
    pub async fn clear_queue(self: &std::sync::Arc<Self>) {
        if self.link_route(|_| None) || self.lt.is_guest().await {
            return;
        }
        let position = self.current_position();
        // Every load, radio fetch and playlist walk still running is for a queue that is gone.
        self.generation.fetch_add(1, Ordering::SeqCst);
        if !self.queue.lock().await.clear(position) {
            return;
        }
        *self.pending_seek.lock().unwrap() = None;
        let _ = self.player.stop();
        self.latest_position.store(0f64.to_bits(), Ordering::SeqCst);
        self.emit_own("now-playing", serde_json::Value::Null);
        self.emit_own("position", serde_json::json!({ "position": 0.0 }));
        self.emit_own("duration", serde_json::json!({ "duration": 0.0 }));
        if !self.showing_remote() {
            self.app.now_playing(None);
        }
        self.emit_queue().await;
        self.persist_queue().await;
        self.lt_broadcast_queue().await;
        // mpv's stop flips no pause flag, so no Pause reaches a room or a linked phone by itself:
        // the guests would play on.
        self.lt_on_play_state(false).await;
    }

    /// The Autoplay switch flipped. Off: the upcoming tracks autoplay brought in go, so the queue
    /// shows what will actually play. On: a tail that has already run low is topped up now, rather
    /// than when the next track starts and notices.
    pub async fn autoplay_changed(self: &std::sync::Arc<Self>, on: bool) {
        if on {
            let gen = self.generation.load(Ordering::SeqCst);
            self.extend_queue_radio(gen).await;
        } else {
            self.drop_upcoming(|item| item.autoplay).await;
        }
        // The switch's own state, even when no row came or went: the queue panels and a linked
        // phone show it.
        self.emit_queue().await;
    }

    /// Remove every upcoming track `pick` matches. Guests: add-only, no clearing.
    async fn drop_upcoming(self: &std::sync::Arc<Self>, pick: impl Fn(&SongItem) -> bool) {
        if self.lt.is_guest().await {
            return;
        }
        {
            let mut q = self.queue.lock().await;
            if !retain_upcoming(&mut q, |item| !pick(item)) {
                return; // nothing matched, don't touch the lookahead
            }
            // Indices shifted, so a primed lookahead may point at the wrong slot. Drop it
            // unconditionally (cheap; re-primed below), same as toggle_shuffle.
            if q.lookahead_loaded.take().is_some() {
                let _ = self.player.clear_playlist();
            }
        }
        self.emit_queue().await;
        self.persist_queue().await;
        self.prime_lookahead(self.generation.load(Ordering::SeqCst)).await;
        self.lt_broadcast_queue().await;
    }

    /// Broadcast the upcoming queue (everything after current) to the device link and, when
    /// hosting, to the Listen Together room.
    async fn lt_broadcast_queue(&self) {
        let lt_host = self.lt.is_host().await;
        if !lt_host && !self.link.linked() {
            return;
        }
        let queue: Vec<Track> = {
            let q = self.queue.lock().await;
            q.items.iter().skip(q.current + 1).take(SENT_AHEAD).map(song_to_track).collect()
        };
        let mut p = Playback::new(PlaybackKind::SyncQueue);
        p.queue = Some(queue);
        self.link.publish(p.clone());
        if lt_host {
            self.lt_stamp_modes(&mut p).await;
            self.lt.broadcast_playback(p).await;
        }
    }

    /// Host: put our shuffle and repeat on a room broadcast, for the guests' buttons (#603). Not
    /// on the device link's copy: its status carries them already.
    async fn lt_stamp_modes(&self, p: &mut Playback) {
        let q = self.queue.lock().await;
        p.shuffle = Some(q.shuffle_orig.is_some());
        p.repeat = serde_json::to_value(q.repeat).ok().and_then(|v| v.as_str().map(str::to_string));
    }

    // --- Device link (crate::devicelink) ------------------------------------------------------

    /// Apply what the link asks of the player. Remote actions take the same paths as the OS media
    /// keys (`media::handle_event`), so a Listen Together guest's locks still hold.
    pub async fn apply_link(self: &std::sync::Arc<Self>, cmd: LinkCommand) {
        match cmd {
            LinkCommand::Remote(action) => match action {
                // Resume/pause, not toggle: a play that crossed a pause on the wire must not
                // pause, and a Listen Together guest routes through the host (or refuses) rather
                // than pausing mpv locally (#988).
                RemoteAction::Play => self.set_transport(TransportIntent::Play, true).await,
                RemoteAction::Pause => self.set_transport(TransportIntent::Pause, true).await,
                RemoteAction::Next => {
                    if self.lt.is_guest().await {
                        self.lt.guest_control(RemoteAction::Next).await;
                    } else {
                        self.next_in_queue_local().await;
                    }
                }
                RemoteAction::Previous => self.prev_in_queue().await,
                RemoteAction::Seek { position_ms } => {
                    let _ = self.user_seek(position_ms.max(0) as f64 / 1000.0).await;
                }
                RemoteAction::SetVolume { volume } => {
                    let v = (volume.clamp(0.0, 1.0) * 100.0).round() as i64;
                    self.change_volume(|_| v);
                }
                RemoteAction::PlayTrack { track } => {
                    if crate::listentogether::shareable(&track) {
                        self.play_song(track_to_song(&track)).await;
                    }
                }
                RemoteAction::PlayTracks { tracks, start, source_id, source_name, shuffle } => {
                    let (items, start) = linkable_songs(&tracks, start);
                    self.play_tracks(items, start, source_id, source_name, shuffle, None, None)
                        .await;
                }
                RemoteAction::PlayIndex { index, id } => {
                    if let Some(i) = self.link_row(index, &id).await {
                        self.play_index(i).await;
                    }
                }
                RemoteAction::Remove { index, id } => {
                    if let Some(i) = self.link_row(index, &id).await {
                        if self.lt.is_guest().await {
                            if let Some((index, id)) =
                                self.lt_wire_row(i).await.filter(|(n, _)| *n > 0)
                            {
                                self.lt.guest_control(RemoteAction::Remove { index, id }).await;
                            }
                        } else {
                            self.remove_from_queue_local(i).await;
                        }
                    }
                }
                RemoteAction::Move { from, to } => self.move_in_queue(from, to).await,
                RemoteAction::PlayNext { tracks, from } => {
                    self.play_next(linkable_songs(&tracks, None).0, from).await
                }
                RemoteAction::AddToQueue { tracks, from } => {
                    self.add_to_queue(linkable_songs(&tracks, None).0, from, None).await
                }
                RemoteAction::ClearQueued => self.clear_queued().await,
                RemoteAction::SetShuffle { on } => self.switch_shuffle(on).await,
                RemoteAction::SetRepeat { mode } => {
                    if let Ok(mode) = serde_json::from_value(serde_json::Value::String(mode)) {
                        self.set_repeat(mode).await;
                    }
                }
                RemoteAction::SetAutoplay { on } => {
                    self.db.set_setting("autoplay", if on { "true" } else { "false" });
                    self.autoplay_changed(on).await;
                }
                // The session only hands this over when we aren't the player.
                RemoteAction::TakeOver => {}
            },
            LinkCommand::TakeOver => self.link_continue_here().await,
            LinkCommand::Changed => self.link_remote_refresh().await,
            LinkCommand::HostLost => {
                if self.is_playing.load(Ordering::Relaxed) {
                    let _ = self.player.pause();
                }
            }
            LinkCommand::Republish => {
                if self.is_playing.load(Ordering::Relaxed) {
                    let pos_ms = (self.current_position() * 1000.0) as i64;
                    if let Some(p) = self.current_change_track(pos_ms, true).await {
                        self.link.publish(p);
                        self.link_publish_volume();
                        self.link_publish_status().await;
                    }
                }
            }
        }
    }

    // --- Showing another device (Spotify Connect style) ---------------------------------------

    /// Show another linked device's playback in the windows, or stop. It is shown while that device
    /// is the player, online and recent (`LinkSession::remote_view`) and nothing plays here. Runs on
    /// every link change and every play/pause here.
    pub async fn link_remote_refresh(self: &std::sync::Arc<Self>) {
        let view =
            if self.is_playing.load(Ordering::Relaxed) { None } else { self.link.remote_view() };
        match view {
            Some(v) => {
                let first = !self.remote_on.swap(true, Ordering::SeqCst);
                if first {
                    self.link.set_showing_remote(true);
                    self.spawn_remote_ticker();
                }
                self.emit_remote(&v, first);
            }
            None => {
                if self.remote_on.swap(false, Ordering::SeqCst) {
                    self.link.set_showing_remote(false);
                    self.emit_own_playback().await;
                }
            }
        }
    }

    pub fn showing_remote(&self) -> bool {
        self.remote_on.load(Ordering::SeqCst)
    }

    /// The windows' playback events from this desktop's own player. Quiet while they show another
    /// device's, which `emit_remote` sends instead.
    fn emit_own<S: serde::Serialize + Clone>(&self, event: &str, payload: S) {
        if !self.showing_remote() {
            let _ = self.app.emit(event, payload);
        }
    }

    /// The other device's position four times a second while it plays, as mpv's ticks would be.
    fn spawn_remote_ticker(self: &std::sync::Arc<Self>) {
        let gen = self.remote_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        crate::rt::spawn(async move {
            while me.showing_remote() && me.remote_gen.load(Ordering::SeqCst) == gen {
                let now = std::time::Instant::now();
                let held = me.remote_hold.lock().unwrap().is_some_and(|t| t > now);
                if let Some(v) = me.link.remote_view().filter(|v| v.playing && !held) {
                    let position = v.position_ms as f64 / 1000.0;
                    let _ = me.app.emit("position", serde_json::json!({ "position": position }));
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        });
    }

    /// The other device's playback, through the events the windows already follow. `all` sends
    /// everything; otherwise the track and queue only when they changed.
    fn emit_remote(&self, v: &RemoteView, all: bool) {
        let queue = remote_queue_json(v);
        let sig = queue.to_string();
        let duration_ms = remote_duration_ms(v);
        let key = format!("{}:{duration_ms}", v.track.id);
        let mut sent = self.remote_sent.lock().unwrap();
        if all || sent.0 != key {
            let mut song = track_to_song(&v.track);
            if duration_ms > 0 {
                song.duration = Some(format_duration(duration_ms));
            }
            let now = Self::now_playing_json(&song, "remote", false);
            let _ = self.app.emit("now-playing", now);
            self.app.now_playing(Some(&song));
            let duration = duration_ms as f64 / 1000.0;
            let _ = self.app.emit("duration", serde_json::json!({ "duration": duration }));
            // The OS widget too: its keys already reach the other device (`link_route`).
            self.media_show(&song);
            if let Some(m) = &self.media {
                m.set_duration(duration, 1.0);
            }
            sent.0 = key;
        }
        if all || sent.1 != sig {
            if let Some(m) = &self.media {
                let repeat = serde_json::from_value(queue["repeat"].clone()).unwrap_or_default();
                m.set_modes(queue["shuffle"].as_bool().unwrap_or_default(), repeat);
            }
            let _ = self.app.emit("queue-changed", queue);
            sent.1 = sig;
        }
        let _ = self.app.emit("playback-state", if v.playing { "playing" } else { "paused" });
        let position = v.position_ms as f64 / 1000.0;
        let _ = self.app.emit("position", serde_json::json!({ "position": position }));
        if let Some(m) = &self.media {
            m.set_playback(v.playing, position, 1.0);
        }
    }

    /// Back from showing another device: the windows get this desktop's own playback again.
    async fn emit_own_playback(&self) {
        *self.remote_sent.lock().unwrap() = Default::default();
        let snap = self.playback_snapshot().await;
        let paused = snap["paused"].as_bool().unwrap_or(true);
        let _ = self.app.emit("now-playing", &snap["now"]);
        let _ = self.app.emit("playback-state", if paused { "paused" } else { "playing" });
        let _ = self.app.emit("position", serde_json::json!({ "position": snap["position"] }));
        let _ = self.app.emit("duration", serde_json::json!({ "duration": snap["duration"] }));
        // The windows hold the other device's rows: send ours whole, not just the index.
        self.last_queue_fingerprint.store(0, Ordering::Relaxed);
        self.emit_queue().await;
        // And the OS widget its own track back.
        let current = self.current_item().await;
        self.app.now_playing(current.as_ref());
        if let Some(item) = &current {
            self.media_show(item);
        }
        if let Some(m) = &self.media {
            let speed = self.player.speed();
            m.set_duration(snap["duration"].as_f64().unwrap_or(0.0), speed);
            m.set_playback(!paused, self.current_position(), speed);
        }
    }

    /// While the windows show another device, playback goes there: `action` picks what to send
    /// (nothing, for what it can't do). True when the call was the other device's.
    fn link_route(&self, action: impl FnOnce(&RemoteView) -> Option<RemoteAction>) -> bool {
        if !self.showing_remote() {
            return false;
        }
        let Some(v) = self.link.remote_view() else { return false };
        if let Some(a) = action(&v) {
            self.link.remote(a, None);
        }
        true
    }

    /// The device picker: play on `device_id`, or on this desktop when it is empty.
    pub async fn link_play_on(self: &std::sync::Arc<Self>, device_id: String) {
        if device_id.is_empty() {
            self.link_continue_here().await;
        } else if self.link.player_id().as_deref() == Some(device_id.as_str()) {
            // It played last: it picks its own song up again.
            self.link.remote(RemoteAction::Play, None);
        } else {
            // What plays here moves there, where it is.
            self.link.remote(RemoteAction::TakeOver, Some(device_id));
        }
    }

    /// Continue here: play what another linked device is playing, from where it is now, with its
    /// upcoming queue. A normal queue from then on (autoplay, history, Previous's context), unlike
    /// a Listen Together guest's. Starting it is the takeover that pauses the other device.
    pub async fn link_continue_here(self: &std::sync::Arc<Self>) {
        if self.lt.is_guest().await {
            self.emit_guest_hint();
            return;
        }
        let Some((track, ..)) = self.link.handoff() else { return };
        // Resolve first, into the URL cache, while the other device keeps playing: the load below
        // is then quick, and the position read after it is where the music is now.
        if let Err(e) = self.resolve(&track.id, false, track.duration_ms / 1000).await {
            self.emit_error(&track.id, &e.to_string());
            return;
        }
        let Some((track, upcoming, position_ms, repeat)) = self.link.handoff() else { return };
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let position = self.current_position();
        {
            let mut q = self.queue.lock().await;
            q.keep_context(position);
            q.items = std::iter::once(&track).chain(&upcoming).map(track_to_song).collect();
            q.epoch += 1;
            q.current = 0;
            q.lookahead_loaded = None;
            q.radio_seed = None; // autoplay carries on from the last track, as after play_song
            q.source_id = None;
            q.source_name = None;
            q.radio = false;
            q.hydrating = None;
            q.shuffle_orig = None;
            q.dynamic = false;
            // Its repeat comes along. A player too old to say leaves ours as it is.
            if let Ok(repeat) = serde_json::from_value(repeat.into()) {
                q.repeat = repeat;
                let _ = self.player.set_loop_file(self.loops_file(repeat));
            }
        }
        *self.pending_seek.lock().unwrap() = Some((track.id.clone(), position_ms as f64 / 1000.0));
        if self.start_current(gen).await {
            self.prime_lookahead(gen).await;
        }
    }

    /// Host: run a guest's control (#603) the way the host's own click runs, so the broadcast that
    /// follows is the usual one and the host stays the room's only clock.
    async fn lt_guest_control(self: &std::sync::Arc<Self>, action: RemoteAction) {
        let row = |index, id: Option<String>| async move {
            let q = self.queue.lock().await;
            guest_row(&q.items, q.current, index, id.as_deref())
        };
        match action {
            RemoteAction::PlayIndex { index, id } => {
                if let Some(i) = row(index, Some(id)).await {
                    self.play_index(i).await;
                }
            }
            RemoteAction::Remove { index, id } => {
                if let Some(i) = row(index, Some(id)).await {
                    self.remove_from_queue_local(i).await;
                }
            }
            RemoteAction::Move { from, to } => {
                if let (Some(from), Some(to)) = (row(from, None).await, row(to, None).await) {
                    self.move_in_queue(from, to).await;
                }
            }
            other => self.apply_link(LinkCommand::Remote(other)).await,
        }
    }

    /// Guest: a row of this queue as the host counts it ([`guest_row`]), with its track. One that
    /// has played is 0 like the playing one, told from it by its track.
    async fn lt_wire_row(&self, index: usize) -> Option<(usize, String)> {
        let q = self.queue.lock().await;
        Some((index.saturating_sub(q.current), q.items.get(index)?.video_id.clone()))
    }

    /// Guest: show the host's shuffle and repeat (#603). Repeat one loops here too, as it does on
    /// the host: the host's loop sends the room nothing, so this player would stop at the end.
    async fn lt_apply_modes(&self, shuffle: bool, repeat: &str) {
        {
            let mut q = self.queue.lock().await;
            q.room_shuffle = shuffle;
            if q.own_repeat.is_none() {
                q.own_repeat = Some(q.repeat);
            }
            q.repeat = serde_json::from_value(serde_json::Value::String(repeat.into()))
                .unwrap_or(RepeatMode::Off);
            // Set before joining: the room's tracks end when the host's do.
            if self.take_sleep_at_track_end() {
                self.emit_sleep_timer();
            }
            let _ = self.player.set_loop_file(self.loops_file(q.repeat));
        }
        self.emit_queue().await;
    }

    /// Guest: mirror the host's upcoming queue into the local one (everything after current), so
    /// the up-next panel reflects adds/removes the moment they happen.
    async fn lt_mirror_queue(&self, upcoming: Vec<Track>) {
        {
            let mut q = self.queue.lock().await;
            let keep = q.current + 1;
            q.items.truncate(keep);
            q.items.extend(upcoming.iter().map(track_to_song));
            // The host's queue now: no suggestions of our own go into it (`top_up_suggestions`).
            q.dynamic = false;
        }
        self.emit_queue().await;
    }
}

/// Explicit play/pause intent, as opposed to a bare toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportIntent {
    Play,
    Pause,
    Toggle,
}

/// How a play/pause/toggle command should act once Device Link routing has been ruled out (#988).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportDecision {
    Noop,
    GuestRemote { play: bool },
    GuestBlocked,
    LocalPlay,
    LocalPause,
    LocalToggle,
}

fn decide_transport(
    intent: TransportIntent,
    is_playing: bool,
    is_guest: bool,
    guest_control: bool,
) -> TransportDecision {
    if is_guest {
        let want_playing = match intent {
            TransportIntent::Play => true,
            TransportIntent::Pause => false,
            TransportIntent::Toggle => !is_playing,
        };
        if want_playing == is_playing {
            return TransportDecision::Noop;
        }
        return if guest_control {
            TransportDecision::GuestRemote { play: want_playing }
        } else {
            TransportDecision::GuestBlocked
        };
    }
    match intent {
        TransportIntent::Play if is_playing => TransportDecision::Noop,
        TransportIntent::Play => TransportDecision::LocalPlay,
        TransportIntent::Pause => TransportDecision::LocalPause,
        TransportIntent::Toggle => TransportDecision::LocalToggle,
    }
}

/// Host: the queue index of a row a guest names (#603). A guest's queue is the one it was sent
/// (`current_change_track`): the playing track at 0, then the rows after it that may cross the
/// wire, so a local file here is not counted. With `id` the row must hold that track; a queue that
/// moved meanwhile is searched for it, and 0 is also how a guest names a track that has played.
fn guest_row(items: &[SongItem], current: usize, index: usize, id: Option<&str>) -> Option<usize> {
    let at = match index {
        0 => Some(current).filter(|&i| i < items.len()),
        n => (current + 1..items.len())
            .filter(|&i| crate::listentogether::shareable_id(&items[i].video_id))
            .nth(n - 1),
    };
    let Some(id) = id else { return at };
    let named = |i: &usize| items[*i].video_id == id;
    let played = 0..if index == 0 { current.min(items.len()) } else { 0 };
    at.filter(named)
        .or_else(|| played.rev().find(named))
        .or_else(|| (current + 1..items.len()).find(named))
}

/// How many of the coming rows a room or a linked device is sent.
const SENT_AHEAD: usize = 50;

/// Guest: whether the host plays the open song once more (repeat, or picked again), which counts as
/// a new play. The room is told of the same song too when somebody comes in, further on in it.
fn starts_over(room_ms: f64, here_ms: f64) -> bool {
    room_ms < 5_000.0 && here_ms > room_ms + 10_000.0
}

/// Guest: cut `items`, the room's rows with the one at `current` playing, down to what goes above
/// the host's new track (#971): all that played, the one it replaces included. Not when it is the
/// same one loaded again, and when the host went back, not what is coming up once more: then the
/// rows since `track` are the ones that follow it.
fn room_history(items: &mut Vec<SongItem>, current: usize, track: &str, upcoming: &[Track]) {
    items.truncate(current + 1);
    let back = (0..items.len()).rev().find(|&at| {
        let since = &items[at + 1..];
        items[at].video_id == track
            && (since.len() <= upcoming.len() || upcoming.len() == SENT_AHEAD)
            && since.iter().zip(upcoming).all(|(a, b)| a.video_id == b.id)
    });
    if let Some(at) = back {
        items.truncate(at);
    }
}

pub fn song_to_track(s: &SongItem) -> Track {
    Track {
        id: s.video_id.clone(),
        title: s.title.clone(),
        artist: s.artists.clone(),
        thumbnail: s.thumbnail.clone(),
        duration_ms: parse_duration_ms(s.duration.as_deref()),
        queued_by: s.queued_by.clone(),
    }
}

/// Rows of history and of what's coming that a linked device's queue view gets. ponytail: a
/// window, not the queue; a 5,000-track queue would blow the server's status cap. A remote that
/// scrolls past the window sees where it ends.
const LINK_HISTORY: usize = 20;
const LINK_UPCOMING: usize = 100;

/// The queue around the playing track, for the linked devices (`devicelink::publish_status`).
fn link_status(q: &QueueState, autoplay: bool) -> listen_protocol::LinkStatus {
    let start = q.current.saturating_sub(LINK_HISTORY).min(q.items.len());
    let end = (q.current + 1 + LINK_UPCOMING).min(q.items.len());
    listen_protocol::LinkStatus {
        items: q.items[start..end]
            .iter()
            .map(|s| listen_protocol::LinkItem {
                track: song_to_track(s),
                queued: s.queued,
                queued_end: s.queued_end,
                queued_from: s.queued_from.clone(),
                autoplay: s.autoplay,
                suggested: s.suggested,
            })
            .collect(),
        offset: start,
        current: q.current.saturating_sub(start),
        shuffle: q.shuffle_orig.is_some(),
        dynamic: q.dynamic,
        repeat: serde_json::to_value(q.repeat)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
        source: q.source_name.clone(),
        autoplay: Some(autoplay),
    }
}

/// Another device's queue as the queue panel takes it (`emit_queue`'s shape): its own, or until it
/// sends one, its track and the room's upcoming ones.
fn remote_queue_json(v: &RemoteView) -> serde_json::Value {
    let (items, current, shuffle, repeat, source): (
        Vec<SongItem>,
        usize,
        bool,
        &str,
        Option<&str>,
    ) = match &v.status {
        Some(s) if !s.items.is_empty() => (
            s.items
                .iter()
                .map(|i| SongItem {
                    queued: i.queued,
                    queued_end: i.queued_end,
                    queued_from: i.queued_from.clone(),
                    autoplay: i.autoplay,
                    suggested: i.suggested,
                    ..track_to_song(&i.track)
                })
                .collect(),
            s.current.min(s.items.len() - 1),
            s.shuffle,
            s.repeat.as_str(),
            s.source.as_deref(),
        ),
        _ => (
            std::iter::once(&v.track).chain(&v.upcoming).map(track_to_song).collect(),
            0,
            false,
            "off",
            None,
        ),
    };
    serde_json::json!({
        "items": items,
        "currentIndex": current,
        "shuffle": shuffle,
        // Only with the device's own rows: the fallback shows no shuffle.
        "dynamic": shuffle && v.status.as_ref().is_some_and(|s| s.dynamic),
        "repeat": repeat,
        "sourceName": source,
        "sourceId": null,
        "prevTrack": null,
        "autoplay": v.status.as_ref().and_then(|s| s.autoplay),
    })
}

/// The other device's track length: what it announced, or when it announced none (the track had
/// only just started there), the playing row of the queue it sent since.
fn remote_duration_ms(v: &RemoteView) -> i64 {
    if v.track.duration_ms > 0 {
        return v.track.duration_ms;
    }
    v.status
        .as_ref()
        .and_then(|s| s.items.get(s.current))
        .filter(|i| i.track.id == v.track.id)
        .map_or(0, |i| i.track.duration_ms)
}

/// Queue row `index` of what the windows show of another device: its place in that device's
/// queue, and its id. None until the device has sent where its rows are.
fn remote_row(v: &RemoteView, index: usize) -> Option<(usize, String)> {
    let s = v.status.as_ref()?;
    Some((s.offset + index, s.items.get(index)?.track.id.clone()))
}

/// A list for another device: its YouTube rows (local files can't play there), at most
/// `REMOTE_LIST` around the tapped one, which keeps its place. ponytail: the window, not a huge
/// playlist; the server's message cap is 256 KiB.
fn remote_list(items: &[SongItem], start: Option<usize>) -> (Vec<Track>, Option<usize>) {
    const REMOTE_LIST: usize = 500;
    let mut tracks = Vec::new();
    let mut at = None;
    for (i, s) in items.iter().enumerate() {
        let t = song_to_track(s);
        if !crate::listentogether::shareable(&t) {
            continue;
        }
        if start == Some(i) {
            at = Some(tracks.len());
        }
        tracks.push(t);
    }
    let from = at
        .unwrap_or(0)
        .saturating_sub(REMOTE_LIST / 2)
        .min(tracks.len().saturating_sub(REMOTE_LIST));
    let end = (from + REMOTE_LIST).min(tracks.len());
    (tracks[from..end].to_vec(), at.map(|a| a - from))
}

/// A remote's list as queue rows, with its tapped row's index kept on the same track. Only
/// YouTube ids can be played here; anything else is dropped on the way.
fn linkable_songs(tracks: &[Track], start: Option<usize>) -> (Vec<SongItem>, Option<usize>) {
    let mut out = Vec::with_capacity(tracks.len());
    let mut at = None;
    for (i, t) in tracks.iter().enumerate() {
        if !crate::listentogether::shareable(t) {
            continue;
        }
        if start == Some(i) {
            at = Some(out.len());
        }
        out.push(track_to_song(t));
    }
    (out, at)
}

fn track_to_song(t: &Track) -> SongItem {
    SongItem {
        video_id: t.id.clone(),
        title: t.title.clone(),
        artists: t.artist.clone(),
        artist_id: None,
        artist_runs: Vec::new(),
        album: None,
        album_id: None,
        year: None,
        duration: if t.duration_ms > 0 { Some(format_duration(t.duration_ms)) } else { None },
        play_count: None,
        thumbnail: t.thumbnail.clone(),
        set_video_id: None,
        added_by: None,
        added_by_avatars: Vec::new(),
        added_at: None,
        rating: None,
        queued_by: t.queued_by.clone(),
        queued: false,
        queued_end: false,
        queued_from: None,
        autoplay: false,
        suggested: false,
        is_video: false,
        // Not on the wire either; `lt_load` backfills it from the guest's `/player`.
        is_episode: false,
        // Only the host switches versions (`switch_version`), so a guest's row needs no twin.
        counterpart: None,
        counterpart_thumbnail: None,
        counterpart_segments: Vec::new(),
        // The Listen Together wire shape carries no upload flag either; a guest could not stream
        // the host's upload anyway, so false is the right answer, not a lossy one.
        is_upload: false,
        // The Listen Together wire shape carries no badge, so a mirrored guest queue shows none.
        explicit: false,
        // Same: no menu came with a mirrored row, so there is no library token to offer.
        library: None,
    }
}

/// Where an "Add to queue" lands: the tail of the queue, behind the rest of the album or playlist
/// that is playing and everything added before it, so it plays when they are done (#369). "Play
/// next" is the way to hear something sooner. Ahead of autoplay's continuation, though: that is
/// filler the user never picked, and it tops itself up forever.
///
/// A radio is that kind of filler from its first track, so there an add goes behind the manual
/// adds right after the playing track instead.
fn enqueue_at(q: &QueueState) -> usize {
    let start = (q.current + 1).min(q.items.len());
    if q.radio {
        let mut at = start;
        while q.items.get(at).is_some_and(|i| i.queued || i.queued_end) {
            at += 1;
        }
        return at;
    }
    q.items[start..].iter().position(|i| i.autoplay).map_or(q.items.len(), |p| start + p)
}

/// Where the rest of the playing album or playlist goes as its pages arrive: behind what is
/// already queued of it, in front of the user's own adds at the tail and of autoplay.
fn context_end(q: &QueueState) -> usize {
    let mut at = (q.current + 1).min(q.items.len());
    while q.items.get(at).is_some_and(|i| i.queued) {
        at += 1;
    }
    q.items[at..].iter().position(|i| i.queued_end || i.autoplay).map_or(q.items.len(), |p| at + p)
}

/// Drop the copies of `ids` already waiting in the manual block (upcoming, either marker): the
/// same song added again is *moved*, never doubled, with or without the setting. "Play next" on a
/// row you can see in the queue means move it up, and a second identical row is no answer to that.
/// Played and playing rows stay, and so do the playlist's own rows — queueing one of those is a
/// deliberate copy. Returns whether anything went.
fn drop_manual_copies(items: &mut Vec<SongItem>, current: usize, ids: &HashSet<&str>) -> bool {
    let n = items.len();
    let mut i = 0;
    items.retain(|it| {
        let keep =
            i <= current || !((it.queued || it.queued_end) && ids.contains(it.video_id.as_str()));
        i += 1;
        keep
    });
    items.len() != n
}

/// Drop every copy of `ids` already in the queue, so a manual add moves the track instead of
/// duplicating it (the "prevent duplicates" setting). The playing track is never dropped, and
/// `current` follows its own track down. Returns whether anything went.
fn drop_duplicates(items: &mut Vec<SongItem>, current: &mut usize, ids: &HashSet<&str>) -> bool {
    let mut removed = false;
    for i in (0..items.len()).rev() {
        if i != *current && ids.contains(items[i].video_id.as_str()) {
            items.remove(i);
            if i < *current {
                *current -= 1;
            }
            removed = true;
        }
    }
    removed
}

/// Keep only the upcoming tracks `keep` accepts; played and playing ones always stay. Returns
/// whether anything went. The pre-shuffle snapshot loses the same tracks, or turning shuffle off
/// would bring them back.
fn retain_upcoming(q: &mut QueueState, keep: impl Fn(&SongItem) -> bool) -> bool {
    let cur = q.current;
    let before = q.items.len();
    let mut i = 0;
    q.items.retain(|item| {
        let k = i <= cur || keep(item);
        i += 1;
        k
    });
    if q.items.len() == before {
        return false;
    }
    if let Some(orig) = q.shuffle_orig.as_mut() {
        let left: HashSet<&str> = q.items.iter().map(|i| i.video_id.as_str()).collect();
        orig.retain(|item| keep(item) || left.contains(item.video_id.as_str()));
    }
    true
}

/// The single moves (`from`, then `to`) that bring `rows` together in front of `slot`, in their
/// order. The ones above it go last row first and the ones below it first row first, so no move
/// renumbers a row still to come.
fn move_steps(mut rows: Vec<usize>, slot: usize) -> Vec<(usize, usize)> {
    rows.sort_unstable();
    rows.dedup();
    let above = rows.partition_point(|&r| r < slot);
    let up = rows[..above].iter().rev().zip(1..).map(|(&r, n)| (r, slot - n));
    let down = rows[above..].iter().zip(slot..).map(|(&r, to)| (r, to));
    up.chain(down).collect()
}

/// Where a "Play next" track goes: right after the current song, behind any earlier "Play next"
/// adds (`queued`, FIFO — includes solo adds, guest suggestions, and host adds), ahead of anything
/// added with "Add to queue" (`queued_end`) and of the upcoming playlist.
fn guest_insert_index(items: &[SongItem], current: usize) -> usize {
    let mut at = (current + 1).min(items.len());
    while items.get(at).map(|i| i.queued).unwrap_or(false) {
        at += 1;
    }
    at
}

/// The autoplay radio seed for a queue source: playlist/album pages pass their playlist id
/// (`VL…` browseId or bare `OLAK5uy_…`/`PL…`) → `RDAMPL<id>` playlist radio. `None` (single
/// song / artist top-songs) → no pinned seed; autoplay seeds `RDAMVM<last video>` at extension
/// time instead. A playlist on this machine has no YouTube radio, so it gets no seed either, while
/// keeping its `source_id` (that is what the player's "Remove from this playlist" writes to).
fn radio_seed_for(source_id: Option<String>) -> Option<String> {
    source_id.filter(|id| !is_local_playlist(id)).map(|id| {
        let id = id.strip_prefix("VL").unwrap_or(&id);
        // A mix id already *is* a radio playlist; wrapping it in another `RDAMPL` asks for a
        // playlist YouTube has never heard of. This is the seed that continues a mix past the page
        // the UI had loaded, since `fill_playlist` deliberately doesn't walk one.
        if id.starts_with("RD") {
            id.to_owned()
        } else {
            format!("RDAMPL{id}")
        }
    })
}

/// Replace everything after the playing track with a radio, keeping the history, the current song
/// and any unplayed manual adds. Deduped against what survives, so the seed can't come round again
/// two tracks later. The tracks aren't marked `autoplay`: this queue is what the user asked for,
/// not filler appended behind one.
fn splice_radio_into(
    q: &mut QueueState,
    items: Vec<SongItem>,
    seed: String,
    title: Option<String>,
) {
    let carried = upcoming_queued(&q.items, q.current);
    q.items.truncate(q.current + 1);
    q.items.extend(carried);
    let mut seen: HashSet<String> = q.items.iter().map(|i| i.video_id.clone()).collect();
    for item in items {
        if seen.insert(item.video_id.clone()) {
            q.items.push(item);
        }
    }
    q.radio_seed = Some(seed);
    q.source_name = title;
    q.source_id = None; // a radio is nobody's playlist to edit
    q.radio = true;
    // A radio is all suggestions already (`dynamic_allowed`).
    q.dynamic = false;

    // Shuffle is sticky across queues: re-snapshot the new order as the "original", then shuffle
    // what's upcoming (same handling as a radio hydration in `play_song`).
    if q.shuffle_orig.is_some() {
        q.shuffle_orig = Some(q.items.clone());
        let cur = q.current;
        // A radio's adds already sit right behind the playing track, pinned either way.
        shuffle_upcoming(&mut q.items, cur, false);
    }
}

/// How many already-played rows an endlessly-extending queue keeps behind the play pointer.
///
/// Autoplay appends forever and nothing used to drop anything, so a long session grew the item list
/// without bound (measured 336,776 bytes of `queue_json` on a real install). Every append re-emits
/// the whole list as a JavaScript source string and rewrites the whole blob, so the per-track cost
/// rose with how long you had been listening. 200 is past any plausible scroll-back in the panel.
const KEEP_PLAYED: usize = 200;

/// The track the panel's "Back to …" offers, which is the one `restore_prev_context` would start.
/// `None` unless the restore is actually reachable: a kept queue, and the pointer still at the head
/// of the one that replaced it. So the line appears with the new queue and goes away by itself the
/// moment playback moves on from it.
fn prev_track_title(q: &QueueState) -> Option<&str> {
    if q.current != 0 {
        return None;
    }
    let prev = q.prev_context.as_ref()?;
    Some(prev.items[prev.current].title.as_str())
}

/// Drop played rows beyond `keep` from the front, returning how many were removed so the caller can
/// rebase every index that pointed into `items`.
fn trim_played(items: &mut Vec<innertube::SongItem>, current: usize, keep: usize) -> usize {
    let drop = current.saturating_sub(keep);
    if drop == 0 {
        return 0;
    }
    items.drain(..drop);
    drop
}

/// [`AppState::freshen_radio`]'s order: songs not in `heard` keep YouTube's order and go first,
/// then the heard ones, least recently heard first, so a page heard end to end still rotates.
fn freshen(items: &mut [SongItem], heard: &std::collections::HashMap<String, i64>) {
    // Stable, and `None` sorts before any `Some`.
    items.sort_by_key(|i| heard.get(&i.video_id).copied());
}

/// Append radio-continuation tracks to the queue: dedupe against `existing` (the whole current
/// queue + everything appended this hop), cap at `cap`, and mark each as `autoplay` so the UI can
/// show where the chosen queue ends and autoplay begins. Returns how many were appended.
fn merge_radio(
    items: &mut Vec<SongItem>,
    fresh: Vec<SongItem>,
    mut existing: HashSet<String>,
    cap: usize,
) -> usize {
    let mut added = 0;
    for mut item in fresh {
        if added >= cap {
            break;
        }
        if !existing.insert(item.video_id.clone()) {
            continue; // already in the queue (or appended this hop)
        }
        item.autoplay = true;
        items.push(item);
        added += 1;
    }
    added
}

/// What the skip toast blames. "unavailable" is right for a video YouTube would not serve, and
/// wrong for an upload: the file is still there, the session is what failed. Issue #71.
///
/// The outages and `SignInRequired` no longer reach here: `ResolveError::affects_every_track`
/// stops both call sites before they skip anything, because neither says anything about the track.
fn skip_reason(e: &ResolveError) -> &'static str {
    match e {
        ResolveError::UploadUnavailable(_) | ResolveError::SignInRequired(_) => "sign-in needed",
        ResolveError::StreamSilent(_) => "its server did not answer",
        ResolveError::NotOffered(_) => crate::orchestrator::NOT_OFFERED,
        _ => "unavailable",
    }
}

/// Marks a `start_current` in [`AppState::loading`] from its first line until it loads or
/// gives up. `fetch_max`: generations only grow, so a superseded call can't take the slot back.
struct LoadInFlight<'a> {
    slot: &'a AtomicU64,
    gen: u64,
}

impl<'a> LoadInFlight<'a> {
    fn new(slot: &'a AtomicU64, gen: u64) -> Self {
        slot.fetch_max(gen, Ordering::SeqCst);
        Self { slot, gen }
    }
}

impl Drop for LoadInFlight<'_> {
    fn drop(&mut self) {
        // A newer load owns the slot now: leave it.
        let _ = self.slot.compare_exchange(self.gen, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// Whether a `start_current` for the queue as it is now is still in flight.
fn loading_current(loading: u64, generation: u64) -> bool {
    loading != 0 && loading == generation
}

/// The queue index that plays after `current`, honoring repeat-all wrap. `None` at the tail
/// when repeat is off (exhausted) or one (mpv loops the file itself — the queue never advances).
fn next_index(len: usize, current: usize, repeat: RepeatMode) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let next = current + 1;
    if next < len {
        Some(next)
    } else if repeat == RepeatMode::All {
        Some(0)
    } else {
        None
    }
}

/// Un-shuffle: restore the snapshot, re-locate the playing track in it, then drop from what's
/// still *upcoming* anything the shuffle already played (`heard`). Restoring verbatim re-queues
/// those: shuffle through a whole album and the tracks that happen to sit after the last shuffled
/// one in album order come back as "up next" the moment shuffle goes off, even though they just
/// played. Heard tracks *behind* the playing one stay — they're the hidden history, and removing
/// them would only move the playing track's index for no visible gain.
/// ponytail: dupes match by videoId — the same song twice in one queue keeps only its first copy
/// past the playing track; harmless (identical items).
fn unshuffled(
    orig: Vec<SongItem>,
    heard: &HashSet<String>,
    playing_id: &str,
    fallback: usize,
) -> (Vec<SongItem>, usize) {
    let idx = orig
        .iter()
        .position(|i| i.video_id == playing_id)
        .unwrap_or_else(|| fallback.min(orig.len().saturating_sub(1)));
    let mut items = orig;
    let mut i = 0;
    items.retain(|it| {
        let keep = i <= idx || !heard.contains(&it.video_id);
        i += 1;
        keep
    });
    // Manual adds go back where they belong rather than wherever the snapshot happens to hold them
    // (they're appended to it as they're made): "Play next" to the boundary, "Add to queue" behind
    // the playlist (#369). They're queue state, not playlist order. Order among them is kept.
    let tail = items.split_off((idx + 1).min(items.len()));
    let (next, rest): (Vec<_>, Vec<_>) = tail.into_iter().partition(|it| it.queued);
    let (added, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|it| it.queued_end);
    items.extend(next);
    items.extend(rest);
    items.extend(added);
    (items, idx)
}

/// The unplayed manual adds (after `current`, either marker) — carried into a new queue on a
/// context switch so what the user lined up survives them playing something else.
fn upcoming_queued(items: &[SongItem], current: usize) -> Vec<SongItem> {
    items.iter().skip(current + 1).filter(|i| i.queued || i.queued_end).cloned().collect()
}

/// Fisher–Yates over the *upcoming* items only — the playing track and the already-played prefix
/// stay put, and the leading run of manually-queued tracks keeps its spot: "Next in queue" plays
/// next regardless of shuffle (Spotify semantics). Autoplay tracks stay *behind* the remaining
/// queue tracks (each section shuffled within itself) — shuffle never promotes radio filler ahead
/// of the playlist. Dynamic shuffle's suggestions come out first and are lined up again behind
/// the new order ([`interleave_suggestions`]), so they stay spread through it instead of clumping.
fn shuffle_upcoming(items: &mut Vec<SongItem>, current: usize, whole: bool) {
    use rand::seq::SliceRandom;
    let first = (current + 1).min(items.len());
    let (lifted, kept): (Vec<_>, Vec<_>) =
        items.split_off(first).into_iter().partition(|i| i.suggested);
    items.extend(kept);
    let mut start = first;
    while items.get(start).is_some_and(|i| i.queued || (!whole && i.queued_end)) {
        start += 1;
    }
    shuffle_added_runs(&mut items[first..start]);
    if whole && start < items.len() {
        // "Shuffle the whole queue": the playlist and what was added to it are one mix. Play next
        // stays next (pinned above), autoplay stays last: it is filler that tops up from the end.
        items[start..].shuffle(&mut rand::thread_rng());
        items[start..].sort_by_key(|i| i.autoplay);
    } else if start < items.len() {
        // The playlist, then what was added at the tail (#369), then autoplay. Each group stays
        // where it is and is shuffled within itself: an add plays after the playlist, shuffled or
        // not. Stable, so the adds keep their order through the sort.
        let rest = &mut items[start..];
        rest.sort_by_key(|i| (i.autoplay, i.queued_end));
        let playlist = rest.iter().take_while(|i| !i.autoplay && !i.queued_end).count();
        let added = playlist + rest[playlist..].iter().take_while(|i| !i.autoplay).count();
        rest[..playlist].shuffle(&mut rand::thread_rng());
        shuffle_added_runs(&mut rest[playlist..added]);
        rest[added..].shuffle(&mut rand::thread_rng());
    }
    interleave_suggestions(items, current, lifted, whole);
}

/// Dynamic shuffle's spacing: this many of the playlist's own tracks, then a suggestion.
const DYNAMIC_EVERY: usize = 2;

/// Dynamic shuffle asks for more suggestions once this few are left ahead.
const DYNAMIC_AHEAD: usize = 3;

/// A row a suggestion may follow: one of the playlist's own tracks. Not a Play next row, and not
/// an Add to queue row either, unless the whole queue is shuffled as one mix.
fn takes_suggestion(item: &SongItem, whole: bool) -> bool {
    !item.suggested && !item.autoplay && !item.queued && (whole || !item.queued_end)
}

/// Where suggestions go, as indices into `items` before any goes in: one after every
/// [`DYNAMIC_EVERY`] playlist tracks, carrying on after the last suggestion already there so
/// nothing in place moves. Only past `pivot` (the playing track, or the primed one behind it), and
/// not into autoplay. The count runs back from there to the last suggestion, so the tracks already
/// heard count: the playing one is the first of every three, not a free one before the count.
fn suggestion_slots(items: &[SongItem], pivot: usize, whole: bool) -> Vec<usize> {
    let start = (pivot + 1).min(items.len());
    let mut at = items[start..].iter().rposition(|i| i.suggested).map_or(start, |p| start + p + 1);
    let mut run = items[..at]
        .iter()
        .rev()
        .take_while(|i| !i.suggested)
        .filter(|i| takes_suggestion(i, whole))
        .count();
    let mut slots = Vec::new();
    loop {
        // Only straight after one of the playlist's own tracks: a count that came due inside a
        // Play next block waits for the block to end and the next playlist track to play.
        if run >= DYNAMIC_EVERY && at > 0 && takes_suggestion(&items[at - 1], whole) {
            slots.push(at);
            run = 0;
        }
        if at >= items.len() || items[at].autoplay {
            return slots;
        }
        run += usize::from(takes_suggestion(&items[at], whole));
        at += 1;
    }
}

/// Line `fresh` up in [`suggestion_slots`], marked. What doesn't fit is dropped. Returns how many
/// went in.
fn interleave_suggestions(
    items: &mut Vec<SongItem>,
    pivot: usize,
    fresh: Vec<SongItem>,
    whole: bool,
) -> usize {
    let slots = suggestion_slots(items, pivot, whole);
    let placed: Vec<_> = slots.into_iter().zip(fresh).collect();
    // Back to front, so each index is still the one it was computed against.
    for (at, mut item) in placed.iter().rev().cloned() {
        item.suggested = true;
        items.insert(at, item);
    }
    placed.len()
}

/// The track dynamic shuffle's next radio page should be anchored on, when it wants one: the
/// playing track. `None` while more than [`DYNAMIC_AHEAD`] suggestions are lined up, or when
/// there's nowhere left to put another ([`suggestion_slots`]).
fn suggestion_anchor(q: &QueueState, whole: bool) -> Option<String> {
    let current = q.items.get(q.current).filter(|_| q.dynamic)?;
    let ahead = &q.items[q.current + 1..];
    let ahead = &ahead[..ahead.iter().position(|i| i.autoplay).unwrap_or(ahead.len())];
    if ahead.iter().filter(|i| i.suggested).count() > DYNAMIC_AHEAD {
        return None;
    }
    let room = !suggestion_slots(&q.items, q.suggestion_pivot(), whole).is_empty();
    (room && !crate::local::is_local_song(&current.video_id)).then(|| current.video_id.clone())
}

/// Inside a run of manual adds: a whole album/playlist added is a set of tracks like any other, so
/// shuffle each such run in place (un-shuffle restores the real order from the snapshot). Songs
/// queued one at a time carry no `queued_from` and keep their FIFO order: "play this next, then
/// that" is an order the user stated, not one to randomize.
fn shuffle_added_runs(items: &mut [SongItem]) {
    use rand::seq::SliceRandom;
    let mut i = 0;
    while i < items.len() {
        let Some(from) = items[i].queued_from.clone() else {
            i += 1;
            continue;
        };
        let mut end = i + 1;
        while end < items.len() && items[end].queued_from.as_deref() == Some(from.as_str()) {
            end += 1;
        }
        items[i..end].shuffle(&mut rand::thread_rng());
        i = end;
    }
}

/// Append a background-walked playlist page ([`AppState::fill_playlist`]) to a queue that's
/// already playing. The page goes onto `shuffle_orig` in its true order too, so un-shuffle still
/// restores the *whole* playlist and not just the part that had loaded when playback started.
///
/// With shuffle on and `playing`, the unplayed tail is re-shuffled so the new page is mixed through
/// it instead of sitting at the end. The pivot is the primed gapless slot when there is one: that
/// track is already loaded into mpv, so moving it would desync what mpv plays next from what the
/// queue says is next. It was drawn from the same random tail anyway.
///
/// The playing playlist's pages go in front of what the user added at the tail ([`context_end`]),
/// which plays when the playlist is done. A page walked in for "Add to queue" passes
/// `playing: false` and goes right behind its own block, so a second add made while the first is
/// still loading stays behind all of it.
fn append_page(q: &mut QueueState, page: Vec<SongItem>, playing: bool, whole: bool) {
    if let Some(orig) = q.shuffle_orig.as_mut() {
        orig.extend(page.iter().cloned());
    }
    if playing {
        let pivot = q.lookahead_loaded.filter(|&i| i > q.current).unwrap_or(q.current);
        // Dynamic shuffle can suggest a song from a page the walk hadn't reached yet. Now it's a
        // playlist track, so the suggestion goes, unless it's playing or primed: mpv holds those.
        let mut page = page;
        {
            let ids: HashSet<&str> = page.iter().map(|i| i.video_id.as_str()).collect();
            let mut i = 0;
            q.items.retain(|item| {
                let keep = i <= pivot || !item.suggested || !ids.contains(item.video_id.as_str());
                i += 1;
                keep
            });
        }
        // One that stays (heard, playing or primed) becomes the playlist's row in place, and the
        // page's copy (one: a playlist can hold a song twice) doesn't go in again. In place, not
        // dropped: left marked as a suggestion, plain shuffle would take a primed one back out and
        // the playlist would lose the song. Same video id, so whatever mpv holds is still right.
        let end = pivot.min(q.items.len().saturating_sub(1));
        for i in 0..q.items.len().min(end + 1) {
            if !q.items[i].suggested {
                continue;
            }
            if let Some(at) = page.iter().position(|p| p.video_id == q.items[i].video_id) {
                q.items[i] = page.remove(at);
            }
        }
        // What the shuffle opened on is in the queue already. By its id: signed out, YouTube names
        // no rows.
        if let Some(at) = page.iter().position(|p| Some(&p.video_id) == q.opened_on.as_ref()) {
            page.remove(at);
            q.opened_on = None;
        }
        let at = context_end(q);
        q.items.splice(at..at, page);
        if q.shuffle_orig.is_some() {
            shuffle_upcoming(&mut q.items, pivot, whole);
        }
    } else {
        let from = page.first().and_then(|i| i.queued_from.clone());
        let cur = q.current;
        let at = q
            .items
            .iter()
            .rposition(|i| i.queued_end && i.queued_from == from)
            .filter(|&p| p > cur)
            .map_or_else(|| enqueue_at(q), |p| p + 1);
        q.items.splice(at..at, page);
    }
}

/// A mix (`RD…`, reached as the `VLRD…` browseId) is a generated, effectively endless feed rather
/// than a playlist with an end, and `extend_queue_radio` already tops the queue up from its tail.
/// Walking its continuations would fetch page after page for no gain.
pub fn is_mix(source_id: Option<&str>) -> bool {
    source_id.is_some_and(|id| id.strip_prefix("VL").unwrap_or(id).starts_with("RD"))
}

/// The YouTube playlist a queue's `source_id` names, to ask `/next` about (#542). Not a playlist
/// on this machine, nor a mix (YouTube generated its rows), nor an album, whose page already
/// pairs its rows (`InnerTube::album`).
fn playlist_context(source_id: Option<&str>) -> Option<String> {
    let id = source_id.filter(|id| !is_local_playlist(id))?;
    let id = id.strip_prefix("VL").unwrap_or(id);
    (!id.starts_with("RD") && !id.starts_with("OLAK5uy_")).then(|| id.to_owned())
}

/// Shuffle a *fresh* queue around the clicked track (shuffle was already on when it started,
/// Spotify semantics): the clicked track plays first, everything else follows in random order.
/// Returns the new current index (always 0). The swap is fine — everything past 0 is shuffled.
fn shuffle_new_queue(items: &mut Vec<SongItem>, start: usize) -> usize {
    if !items.is_empty() {
        let last = items.len() - 1;
        items.swap(0, start.min(last));
        shuffle_upcoming(items, 0, false); // a fresh queue holds no adds yet
    }
    0
}

/// How much life a cached stream URL needs left before replaying it is worth it: the whole track,
/// plus a minute for the load. Sizing this off the load alone is what broke seeking in hour-long
/// videos (see the call site, issue #188). `duration_secs` is 0 when the queue row has no length,
/// which degrades to the old behavior rather than refusing every cache hit.
fn cache_horizon(now: i64, duration_secs: i64) -> i64 {
    now + 60 + duration_secs.max(0)
}

/// Parse a `"m:ss"` / `"h:mm:ss"` duration string to ms (0 if absent/unparseable).
pub(crate) fn parse_duration_ms(s: Option<&str>) -> i64 {
    let Some(s) = s else { return 0 };
    let parts: Vec<i64> = s.split(':').filter_map(|p| p.trim().parse().ok()).collect();
    let secs = match parts.as_slice() {
        [s] => *s,
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => 0,
    };
    secs * 1000
}

/// A queue row's own length in seconds (0 when it states none).
fn row_secs(item: &SongItem) -> f64 {
    parse_duration_ms(item.duration.as_deref()) as f64 / 1000.0
}

fn format_duration(ms: i64) -> String {
    let total = ms / 1000;
    match total / 3600 {
        0 => format!("{}:{:02}", total / 60, total % 60),
        h => format!("{}:{:02}:{:02}", h, (total % 3600) / 60, total % 60),
    }
}

/// Trade a row's id for its `counterpart` (#442), keeping the old one as the way back. False when
/// there is none.
pub(crate) fn swap_version(item: &mut SongItem) -> bool {
    let Some(other) = item.counterpart.take() else { return false };
    item.counterpart = Some(std::mem::replace(&mut item.video_id, other));
    item.is_video = !item.is_video;
    // Only a pair trades: an album row has art of its own but none for the video it swapped out.
    if let (Some(a), Some(b)) = (item.thumbnail.as_mut(), item.counterpart_thumbnail.as_mut()) {
        std::mem::swap(a, b);
    }
    for seg in &mut item.counterpart_segments {
        std::mem::swap(&mut seg.start_ms, &mut seg.twin_start_ms);
    }
    // `twin_position` walks them in this version's order.
    item.counterpart_segments.sort_by_key(|s| s.start_ms);
    true
}

/// Where the song a radio was started on is in its first page. Started on a music video, YouTube
/// answers with the song it is of, the video only its other version: `exact` turns that row back.
fn seed_row(items: &mut [SongItem], id: &str, exact: bool) -> Option<usize> {
    if let Some(at) = items.iter().position(|i| i.video_id == id) {
        return Some(at);
    }
    let at = items.iter().position(|i| i.counterpart.as_deref() == Some(id))?;
    if exact && swap_version(&mut items[at]) {
        items[at].duration = None; // the other cut's; `backfill_metadata` reads this one's
    }
    Some(at)
}

/// A list's own row holding a music video with no other version known. Not one the listener added.
fn lists_a_video(row: &SongItem) -> bool {
    let added = row.queued || row.queued_end || row.autoplay;
    row.is_video && row.counterpart.is_none() && !added
}

/// Turn a music video's row into its song, the video kept as the other version.
fn take_song(row: &mut SongItem, song: &SongItem) {
    row.counterpart = Some(song.video_id.clone());
    row.counterpart_thumbnail = song.thumbnail.clone();
    row.counterpart_segments = Vec::new();
    swap_version(row);
    row.title = song.title.clone();
    row.duration = song.duration.clone();
    row.explicit = song.explicit;
    row.rating = None; // the video's, and asked anew once the song plays
    row.library = song.library.clone();
    adopt_details(row, song);
}

/// Give each row the twin a playlist's own `/next` pairs it with (#542), over the one it had. A
/// row matches either side of a pair: a playlist entry reaches the queue as the video it holds or
/// as the song YouTube serves it as. True when anything changed.
fn adopt_playlist_twins<'a>(
    rows: impl Iterator<Item = &'a mut SongItem>,
    pairs: &[SongItem],
) -> bool {
    let mut twins = std::collections::HashMap::new();
    for pair in pairs {
        let Some(other) = &pair.counterpart else { continue };
        let mut flipped = pair.clone();
        swap_version(&mut flipped);
        twins.insert(other.as_str(), flipped);
        twins.insert(pair.video_id.as_str(), pair.clone());
    }
    let mut changed = false;
    for row in rows {
        let Some(twin) = twins.get(row.video_id.as_str()) else { continue };
        if row.counterpart != twin.counterpart {
            row.counterpart = None; // the playlist's twin replaces it, art and segments too
        }
        changed |= adopt_twin(row, twin);
    }
    changed
}

/// Fill in the release year, the album and the artist links `into` lacks from `from`, a `/next`
/// row for the same track: search, Home and playlist rows carry no year (#664), and a song started
/// from a linked phone comes with none of them ([`track_to_song`]). True when anything changed.
fn adopt_details(into: &mut SongItem, from: &SongItem) -> bool {
    let mut learned = false;
    for (have, new) in [
        (&mut into.year, &from.year),
        (&mut into.album, &from.album),
        // The album name without its id shows as text, not a link to the album.
        (&mut into.album_id, &from.album_id),
        (&mut into.artist_id, &from.artist_id),
    ] {
        if have.is_none() && new.is_some() {
            have.clone_from(new);
            learned = true;
        }
    }
    if into.artist_runs.is_empty() && !from.artist_runs.is_empty() {
        into.artist_runs.clone_from(&from.artist_runs);
        learned = true;
    }
    learned
}

/// Take `from`'s twin, with its art and segments, when `into` has none, or fill in what `into`
/// lacks for the same twin. True when anything changed.
fn adopt_twin(into: &mut SongItem, from: &SongItem) -> bool {
    let Some(twin) = &from.counterpart else { return false };
    match &into.counterpart {
        None => {
            into.counterpart = Some(twin.clone());
            into.counterpart_thumbnail = from.counterpart_thumbnail.clone();
            into.counterpart_segments = from.counterpart_segments.clone();
            true
        }
        // An album page names the video but carries neither its art nor the segments (#535).
        Some(have) if have == twin => {
            let mut learned = false;
            if into.counterpart_thumbnail.is_none() && from.counterpart_thumbnail.is_some() {
                into.counterpart_thumbnail = from.counterpart_thumbnail.clone();
                learned = true;
            }
            if into.counterpart_segments.is_empty() && !from.counterpart_segments.is_empty() {
                into.counterpart_segments = from.counterpart_segments.clone();
                learned = true;
            }
            learned
        }
        Some(_) => false,
    }
}

/// Where `pos` (seconds into this version) falls in its counterpart, through the segment playing
/// (#520, #535). An intro or a break in the video has no moment in the song, so it lands where the
/// song picks up again; past the last segment, at its end. No segments: the same timestamp.
pub(crate) fn twin_position(pos: f64, segments: &[innertube::Segment]) -> f64 {
    let ms = (pos * 1000.0).round() as i64;
    let twin_ms = match segments.iter().find(|s| ms < s.start_ms + s.duration_ms) {
        Some(s) => s.twin_start_ms + (ms - s.start_ms).max(0),
        None => match segments.last() {
            Some(s) => s.twin_start_ms + s.duration_ms,
            None => return pos,
        },
    };
    twin_ms as f64 / 1000.0
}

/// Whether a row YouTube pairs with its other version should play the music video (#464).
pub fn wants_video(db: &Db) -> bool {
    db.get_setting("music_videos").as_deref() == Some("true")
        && db.get_setting("videos_first").as_deref() != Some("false")
}

/// Put a row on the version [`wants_video`] picked. False when it is already there or has no other.
pub fn prefer_version(item: &mut SongItem, video: bool) -> bool {
    item.is_video != video && swap_version(item)
}

/// Fill a missing item duration from the player response's `lengthSeconds` (e.g. "167") — the
/// exact length of the cut we stream. Never overwrites an existing duration.
/// Repair a queue item from the `/player` response, which is the one thing every entry path (search,
/// album, card, radio, a restored queue, a row replayed out of On Repeat) goes through.
///
/// `length_seconds` fills a duration items from cards/radio arrive without. `author` is
/// `videoDetails.author` from the MAIN client, i.e. YouTube's own artist for the track: it repairs
/// an artist string that is missing (album rows ship the artist column empty) or that is a whole
/// display subtitle rather than a name ("Miley Cyrus • Plastic Hearts • 2020"). A "•" never appears
/// in a real artist line, collabs use "&" and ",". Both shapes reach the player bar, the OS widget
/// and Last.fm, and a wrong artist there is worse than a missing one: it scrobbles as another
/// artist entirely. Rows persisted before this existed are healed the next time they play, because
/// the caller writes the repaired item back into the queue.
fn backfill_metadata(
    item: &mut SongItem,
    length_seconds: Option<&str>,
    author: Option<&str>,
    is_video: Option<bool>,
    is_episode: Option<bool>,
    thumbnail: Option<&str>,
) {
    // A row that arrived with only an id, a title and an artist (a lyric from the Limusic Lyrics
    // history, a saved draft) would play with no cover anywhere, and keep none in the saved queue.
    if item.thumbnail.is_none() {
        item.thumbnail = thumbnail.filter(|t| !t.is_empty()).map(str::to_owned);
    }
    if item.duration.is_none() {
        if let Some(secs) = length_seconds.and_then(|s| s.trim().parse::<i64>().ok()) {
            item.duration = Some(format_duration(secs * 1000));
        }
    }
    // YouTube's own `musicVideoType` outranks whatever the row was parsed with: a card played
    // from a shelf never carried the flag, an album row keeps it after being swapped to its audio
    // id, and a mirrored or restored row has no flag at all. Overwrite, don't OR: a stale `true`
    // on an audio track would put the still album-art "video" on screen (plan 031).
    if let Some(is_video) = is_video {
        item.is_video = is_video;
    }
    if let Some(is_episode) = is_episode {
        item.is_episode = is_episode;
    }
    if let Some(author) = author.map(str::trim).filter(|a| !a.is_empty()) {
        if item.artists.trim().is_empty() || item.artists.contains('•') {
            item.artists = author.to_owned();
            // The per-artist links belong to the string we just replaced; the UI renders them in
            // place of `artists` when they're there, so a stale set would put the bad line back.
            item.artist_runs.clear();
        }
    }
}

/// The level to come up at: what the user left the slider on last run. Written by the UI on
/// commit rather than by `set_volume`, which a drag calls every frame (and every settings write
/// is an fsync). mpv would start at 100 otherwise.
pub fn saved_volume(db: &Db) -> i64 {
    let v = db.get_setting("volume").and_then(|s| s.parse().ok());
    v.filter(|v| (0..=100).contains(v)).unwrap_or(100)
}

/// Crossfade length in seconds, or `None` when it's off. Experimental, so off unless asked for,
/// and clamped to the range the settings slider offers in case the stored value predates it.
pub fn saved_crossfade(db: &Db) -> Option<f64> {
    if db.get_setting("crossfade").as_deref() != Some("true") {
        return None;
    }
    let secs = db.get_setting("crossfade_secs").and_then(|s| s.parse::<f64>().ok());
    Some(secs.filter(|s| s.is_finite()).unwrap_or(5.0).clamp(1.0, 10.0))
}

/// Whether a song the user picks or skips to fades in too. Off, only a song that reaches its own
/// end fades into the next.
fn fades_picked(db: &Db) -> bool {
    db.get_setting("crossfade_manual").as_deref() != Some("false")
}

/// Whether songs of one album run into each other with no fade between them. Off unless asked for:
/// most albums have an end to every song.
fn joins_albums(db: &Db) -> bool {
    db.get_setting("crossfade_skip_album").as_deref() == Some("true")
}

/// Karaoke cache size limit in megabytes (default 2048, valid range 512..=20480).
pub fn saved_karaoke_cache_limit_mb(db: &Db) -> u64 {
    let mb = db
        .get_setting("karaoke_cache_limit_mb")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(2048);
    mb.clamp(512, 20480)
}

pub fn set_saved_karaoke_cache_limit_mb(db: &Db, mb: u64) -> u64 {
    let clamped = mb.clamp(512, 20480);
    db.set_setting("karaoke_cache_limit_mb", &clamped.to_string());
    clamped
}

pub const KARAOKE_VOCALS: &str = "karaoke_vocals";

/// How much of the vocals karaoke leaves in, in percent: none unless asked for.
fn saved_karaoke_vocals(db: &Db) -> u8 {
    let percent = db.get_setting(KARAOKE_VOCALS).and_then(|s| s.parse::<u8>().ok());
    percent.unwrap_or(0).min(100)
}

/// The karaoke quality tier (`light`, the default, `balanced` or `best`). Anything else, such as a
/// model key from before the tiers were named, falls back to the default.
pub fn saved_karaoke_model(db: &Db) -> karaoke::models::ModelId {
    db.get_setting("karaoke_model")
        .as_deref()
        .and_then(karaoke::models::ModelId::from_key)
        .unwrap_or(karaoke::models::ModelId::DEFAULT)
}

pub fn set_saved_karaoke_model(db: &Db, id: karaoke::models::ModelId) -> karaoke::models::ModelId {
    db.set_setting("karaoke_model", id.key());
    id
}

/// Karaoke separation device preference (Auto, Cpu, Gpu).
pub fn saved_karaoke_device(db: &Db) -> karaoke::device::DevicePref {
    db.get_setting("karaoke_device")
        .as_deref()
        .and_then(karaoke::device::DevicePref::from_key)
        .filter(|p| p.supported())
        .unwrap_or_else(karaoke::device::DevicePref::platform_default)
}

pub fn set_saved_karaoke_device(
    db: &Db,
    pref: karaoke::device::DevicePref,
) -> karaoke::device::DevicePref {
    db.set_setting("karaoke_device", pref.key());
    pref
}

/// How far into a track a play counts (context/01 §registerPlayback): halfway, capped at 30s.
/// `duration` is mpv's, which is 0.0 until it reports one, so an unknown length means the full 30s.
pub(crate) fn history_threshold(duration: f64) -> f64 {
    if duration > 1.0 {
        (duration / 2.0).min(30.0)
    } else {
        30.0
    }
}

/// Per-track loudness gain (dB) for a track `loudness_db` over what YouTube Music plays at
/// ([`PlaybackData::loudness_db`]): loud masters get pulled down to that, quiet ones get lifted
/// (#237). The player adds a limiter whenever the gain is positive, so a lifted track can't clip.
///
/// YTM itself never boosts, which left older, quieter masters ~6 dB under their neighbours. Here
/// they are lifted by at most [`MAX_BOOST_DB`].
///
/// `None` means "no filter": on target (or no metadata), mpv gets its `af` cleared rather than a
/// `volume=0dB` no-op in the chain. Callers go through [`AppState::track_gain`], which is where
/// the user's `normalize_volume` switch turns the whole thing off.
// ponytail: no peak data from YouTube, so the boost cap is a guess at how much limiting a dynamic
// master tolerates. Lower MAX_BOOST_DB if classical/jazz sounds squashed.
fn loudness_gain(loudness_db: Option<f64>) -> Option<f64> {
    let gain = (-loudness_db?).clamp(-24.0, MAX_BOOST_DB);
    (gain.abs() >= 0.05).then_some(gain)
}

/// The URL to hand mpv for one resolved track: the loopback chunked proxy when it is up, otherwise
/// the googlevideo URL itself. Local files (no scheme) and non-http schemes pass straight through.
///
/// ffmpeg opens a stream with an open-ended `Range: bytes=X-`, which googlevideo throttles to ~2×
/// realtime; the proxy re-issues it as bounded ranges, which are served at full speed, so both the
/// first play and every seek start sooner. audioproxy.rs has the numbers and the kill-switch.
pub fn mpv_stream_url(data: &PlaybackData) -> String {
    // A user proxy reaches mpv as `http-proxy` (#241), and ffmpeg would send the loopback request
    // through it, and it cannot reach our 127.0.0.1, so audio would go silent. Hand mpv the
    // googlevideo URL instead and let the user's proxy carry it: no chunked proxy, but working
    // playback. Nothing else is lost, because the proxy's own upstream fetch already goes through
    // `http::client()`, which is proxied.
    //
    // A playlist goes direct too, live (#424) or a recording's HLS audio (#802): the chunking proxy
    // serves one byte-range file per registration, and a playlist is text that names other URLs,
    // which mpv has to fetch itself.
    if crate::http::has_proxy() || data.live || player::is_hls(&data.stream_url) {
        return data.stream_url.clone();
    }
    let http = data.stream_url.starts_with("http://") || data.stream_url.starts_with("https://");
    if http {
        if let Some(url) = crate::audioproxy::register(&data.stream_url, &data.headers) {
            return url;
        }
    }
    data.stream_url.clone()
}

fn karaoke_slot_info(q: &QueueState, idx: usize) -> Option<(String, bool, u64)> {
    q.items.get(idx).map(|item| {
        (
            item.video_id.clone(),
            item.is_upload,
            (parse_duration_ms(item.duration.as_deref()) / 1000) as u64,
        )
    })
}

fn karaoke_prepare_request(
    video_id: &str,
    stream_url: String,
    upstream_url: &str,
    headers: &std::collections::HashMap<String, String>,
    dur_secs: i64,
) -> crate::karaoke::PrepareRequest {
    crate::karaoke::PrepareRequest {
        video_id: video_id.to_string(),
        url: stream_url,
        upstream_url: upstream_url.to_string(),
        headers: headers.clone(),
        expected_secs: if dur_secs > 0 { Some(dur_secs as f64) } else { None },
    }
}

/// Most a quiet track is lifted. Every dB of boost is a dB the limiter may have to take back off
/// the peaks, so this is a dynamics budget, not a loudness one: +6 flattened dynamic masters
/// audibly (#298, #300), while +3 still closes most of the gap #237 reported.
const MAX_BOOST_DB: f64 = 3.0;

/// Fingerprint of a queue's track list: what `emit_queue` compares to decide whether the UI
/// already has these rows. Hashes length, `video_id`, and every field the panel renders
/// differently per row (`set_video_id`, `queued`, `queued_end`, `queued_from`, `queued_by`,
/// `autoplay`): two rows identical in all of those are interchangeable in the panel, so staying
/// quiet about a swap between them is correct. Deliberately excludes `duration`, `artists`,
/// `title`, `thumbnail` and `rating`: those are exactly the fields `backfill_metadata` repairs on
/// the playing row, and that repair rides along on the `queue-index` event's `current` field on
/// purpose. Hashing them would send the whole queue on every track start and undo the point of
/// that split.
fn queue_fingerprint(items: &[SongItem]) -> u64 {
    let mut hasher = DefaultHasher::new();
    items.len().hash(&mut hasher);
    for item in items {
        item.video_id.hash(&mut hasher);
        item.set_video_id.hash(&mut hasher);
        item.queued.hash(&mut hasher);
        item.queued_end.hash(&mut hasher);
        item.queued_from.hash(&mut hasher);
        item.queued_by.hash(&mut hasher);
        item.autoplay.hash(&mut hasher);
        // Only when set: `queue_index` stores this hash on disk, and hashing a `false` into every
        // row would turn each queue saved before the flag existed into a mismatch at the first
        // launch after the update, restoring a stale pointer with the position on the wrong track.
        if item.suggested {
            item.suggested.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Dirty key for `queue_json`, which stores more than the rows. `queue_index` carries
/// current/repeat, so anything else the blob holds has to force a blob rewrite by
/// itself. `shuffle_upcoming` only touches rows after `current`, so toggling shuffle while the
/// last track plays leaves `items` byte-identical and the row fingerprint alone would skip the
/// write, losing the shuffle state across a restart.
fn persist_fingerprint(q: &QueueState) -> u64 {
    let mut hasher = DefaultHasher::new();
    queue_fingerprint(&q.items).hash(&mut hasher);
    q.shuffle_orig.is_some().hash(&mut hasher);
    q.dynamic.hash(&mut hasher);
    q.radio_seed.hash(&mut hasher);
    q.source_name.hash(&mut hasher);
    q.source_id.hash(&mut hasher);
    q.radio.hash(&mut hasher);
    hasher.finish()
}

/// The lock `video_id`'s resolves take turns on. Entries nobody holds any more are dropped here,
/// so the map only ever holds the ids being resolved right now.
fn resolve_turn(
    busy: &std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    video_id: &str,
) -> Arc<tokio::sync::Mutex<()>> {
    let mut busy = busy.lock().unwrap();
    busy.retain(|_, turn| Arc::strong_count(turn) > 1);
    busy.entry(video_id.to_owned()).or_default().clone()
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::{
        adopt_details, adopt_playlist_twins, adopt_twin, append_page, backfill_metadata,
        cache_horizon, decide_transport, drop_duplicates, drop_manual_copies, enqueue_at,
        format_duration, freshen, get_url, guest_insert_index, guest_row, history_threshold,
        interleave_suggestions, is_mix, karaoke_prepare_request, link_status, lists_a_video,
        loading_current, loudness_gain, merge_radio, next_index, parse_duration_ms,
        persist_fingerprint, playlist_context, prefer_version, prev_track_title, put_url,
        queue_fingerprint, radio_seed_for, remote_list, remote_queue_json, retain_upcoming,
        seed_row, shuffle_new_queue, shuffle_upcoming, splice_radio_into, suggestion_anchor,
        swap_version, take_song, track_to_song, trim_played, twin_position, unshuffled,
        upcoming_queued, LoadInFlight, QueueState, RepeatMode, Shuffle, TransportDecision,
        TransportIntent, VideoUrls, KEEP_PLAYED, LOCAL_PLAYLIST_PREFIX, MAX_BOOST_DB,
        MAX_STARVE_RELOADS,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn the_sleep_timer_fades_from_the_listeners_level_to_nothing() {
        assert_eq!(super::sleep_gain(super::SLEEP_FADE_MS), 1.);
        assert_eq!(super::sleep_gain(super::SLEEP_FADE_MS * 9), 1.);
        assert_eq!(super::sleep_gain(super::SLEEP_FADE_MS / 2), 0.25);
        assert_eq!(super::sleep_gain(0), 0.);
    }

    /// Two players in one room, each with a real file, output and connection, and how far apart they
    /// are heard. Needs a sync server, a server that has the songs, and no way out to the internet:
    /// `LIMUSIC_STEP="ws://127.0.0.1:8083/ws http://127.0.0.1:8090/a.opus"`. Prints ms, guest behind
    /// the host.
    #[test]
    #[ignore = "needs LIMUSIC_STEP, see above"]
    fn a_guest_is_heard_in_step_with_the_host() {
        use super::{AppState, Arc, Clients, InnerTube, LinkSession, Player};
        struct NoWindow;
        impl crate::host::Frontend for NoWindow {
            fn emit_json(&self, _event: &str, _json: String) {}
        }
        let env = std::env::var("LIMUSIC_STEP").unwrap();
        let (room, songs) = env.split_once(' ').unwrap();
        let ids = ["stepTone001", "stepTone002"];
        let side = |name: &str| {
            let app = crate::host::App::new(NoWindow);
            let dir = std::env::temp_dir().join(format!("limusic-step-{name}"));
            std::fs::create_dir_all(&dir).unwrap();
            let db = Arc::new(crate::db::Db::open(std::path::Path::new(":memory:")).unwrap());
            db.set_setting("autoplay", "false");
            for id in ids {
                let row = crate::db::CachedStream {
                    url: format!("{songs}?{id}"),
                    itag: 251,
                    expires_at: i64::MAX,
                    loudness_db: None,
                    is_video: Some(false),
                    is_episode: Some(false),
                    ping_url: None,
                    ping_client: None,
                    client: None,
                    watchtime_url: None,
                    artists: None,
                    subtitles: None,
                };
                db.put_stream(id, &row, 0);
            }
            let (link, _) = LinkSession::new(app.clone(), db.clone());
            let lastfm = crate::lastfm::spawn(app.clone(), None, None, Default::default());
            let mut player = Player::new(&dir.to_string_lossy()).unwrap();
            let events = player.take_events().unwrap();
            player.set_audio_device(Some(&format!("pipewire/step-{name}")));
            let (lt, mut sync) = crate::listentogether::LtSession::new(
                app.clone(),
                room.into(),
                true,
                false,
                Default::default(),
            );
            let state = Arc::new(AppState::new(
                InnerTube::new(Default::default(), None).unwrap(),
                Clients::bundled(),
                player,
                db.clone(),
                app.clone(),
                Arc::new(crate::orchestrator::tests::orchestrator()),
                lt,
                link,
                crate::friends::FriendsSession::new(app.clone(), db, &dir),
                dir.clone(),
                dir,
                None,
                None,
                lastfm,
            ));
            app.manage(state.clone());
            crate::boot::spawn_event_pump(state.clone(), events);
            let st = state.clone();
            crate::rt::spawn(async move {
                while let Some(cmd) = sync.recv().await {
                    st.apply_sync(cmd).await;
                }
            });
            state
        };
        crate::rt::block_on(async {
            let (host, guest) = (side("host"), side("guest"));
            let wait = |ms| tokio::time::sleep(std::time::Duration::from_millis(ms));
            let off = || {
                let (h, g) = (host.player.clock()?, guest.player.clock()?);
                Some((h - g) * 1000.0)
            };
            let watch = |what: &'static str, secs: u64| {
                let off = &off;
                async move {
                    let mut all = Vec::new();
                    for _ in 0..secs * 4 {
                        wait(250).await;
                        all.push(off().unwrap_or(f64::NAN).round());
                    }
                    println!("{what}: {all:?}");
                    all.pop().unwrap()
                }
            };
            let items = ids
                .map(|id| innertube::SongItem { duration: Some("3:20".into()), ..song(id, None) });
            host.play_tracks(items.to_vec(), Some(0), None, None, false, None, None).await;
            wait(4000).await;
            host.lt.create_room_for_friends("Host".into(), true).await;
            let code = loop {
                wait(50).await;
                let s = host.lt.snapshot().await;
                if let Some(c) = s["roomCode"].as_str().filter(|c| !c.is_empty()) {
                    break c.to_owned();
                }
            };
            guest.lt.join_room(code, "Guest".into()).await;
            let mut last = vec![watch("joined", 14).await];
            host.pause().await;
            wait(1500).await;
            host.play().await;
            last.push(watch("paused and played", 8).await);
            host.user_seek(90.0).await.unwrap();
            last.push(watch("sought", 8).await);
            host.next_in_queue().await;
            last.push(watch("next song", 12).await);
            guest.lt.leave().await;
            host.lt.leave().await;
            assert!(last.iter().all(|o| o.abs() < 50.0), "{last:?}");
        });
    }

    /// The linked devices go by what was published last, so a loop and a start that took a while
    /// each reach them as one seek. An ordinary start sends nothing.
    #[test]
    fn linked_devices_hear_of_a_loop_and_of_a_slow_start() {
        use super::{AppState, Arc, Clients, InnerTube, LinkSession, Player};
        use listen_protocol::{ClientMessage, Playback, PlaybackKind};
        struct NoWindow;
        impl crate::host::Frontend for NoWindow {
            fn emit_json(&self, _event: &str, _json: String) {}
        }
        crate::rt::block_on(async {
            let app = crate::host::App::new(NoWindow);
            let dir = std::env::temp_dir().join(format!("limusic-link-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let db = Arc::new(crate::db::Db::open(std::path::Path::new(":memory:")).unwrap());
            let (link, mut sent) = LinkSession::joined_as_player(app.clone(), db.clone());
            let lastfm = crate::lastfm::spawn(app.clone(), None, None, Default::default());
            let state = AppState::new(
                InnerTube::new(Default::default(), None).unwrap(),
                Clients::bundled(),
                Player::new(&dir.to_string_lossy()).unwrap(),
                db.clone(),
                app.clone(),
                Arc::new(crate::orchestrator::tests::orchestrator()),
                crate::listentogether::LtSession::new(
                    app.clone(),
                    String::new(),
                    false,
                    false,
                    Default::default(),
                )
                .0,
                link,
                crate::friends::FriendsSession::new(app, db, &dir),
                dir.clone(),
                dir.clone(),
                None,
                None,
                lastfm,
            );
            state.is_playing.store(true, Ordering::Relaxed);
            let mut seeks = || {
                std::iter::from_fn(|| sent.try_recv().ok())
                    .filter_map(|m| match m {
                        ClientMessage::Playback(p) if p.kind == PlaybackKind::Seek => {
                            Some(p.position_ms)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            // Where the other devices are when this one's file opens.
            let shown = |position_ms| {
                let mut p = Playback::at(PlaybackKind::ChangeTrack, position_ms);
                p.playing = true;
                state.link.publish(p);
            };

            shown(0);
            state.on_duration(180.0).await;
            for pos in [0.0, 0.25, 0.5] {
                state.on_position(pos).await;
            }
            assert_eq!(seeks(), [0i64; 0], "an ordinary start");

            shown(5_000);
            state.on_duration(200.0).await;
            state.on_position(0.0).await;
            assert_eq!(seeks(), [0i64; 0], "nothing is heard yet");
            for pos in [0.25, 0.5] {
                state.on_position(pos).await;
            }
            assert_eq!(seeks(), [250], "a start five seconds late");

            shown(199_000);
            state.on_looped().await;
            assert_eq!(seeks(), [0], "repeat one");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// Add account must not carry the signed-in account's channel onto the new one: forced through
    /// `account_menu` with the other account's cookie, YouTube answers 400. Its own choice, the
    /// active one's or a saved row's, is what a sign-in keeps.
    #[test]
    fn a_sign_in_keeps_only_its_own_accounts_channel() {
        use crate::db::{account_key, Db, StoredAccount};
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (a, b, c) = ("SID=1; SAPISID=aaa", "SID=2; SAPISID=bbb", "SID=3; SAPISID=ccc");
        db.set_setting("active_account", &account_key(a).unwrap());
        db.set_setting("data_sync_id", "A-channel");
        db.upsert_account(&StoredAccount {
            id: account_key(b).unwrap(),
            session_cookie: b.into(),
            data_sync_id: None,
            selected_identity_json: Some(r#"{"data_sync_id":"B-brand","name":"B"}"#.into()),
            account_json: None,
            visitor_data: None,
            added_at: 1,
        })
        .unwrap();
        // The active account signing in again keeps its channel.
        assert_eq!(super::persisted_choice(&db, a).1.as_deref(), Some("A-channel"));
        // An account saved before gets its own back.
        assert_eq!(super::persisted_choice(&db, b).1.as_deref(), Some("B-brand"));
        // A new one starts with nobody's.
        let (identity, id) = super::persisted_choice(&db, c);
        assert!(identity.is_none() && id.is_none());
    }

    /// The whole point of the video-URL map is answering a reopen without a round trip, so a live
    /// entry has to hit and a stale one has to miss. Getting the second one wrong hands the proxy a
    /// dead googlevideo link for hours.
    /// Discussion 848: what the row looks like once the song took the video's place.
    #[test]
    fn a_video_row_becomes_its_song_and_can_go_back() {
        let mut row = innertube::SongItem {
            video_id: "video".into(),
            title: "Paper Boats (Official Video)".into(),
            artists: "Nora Vale".into(),
            duration: Some("4:05".into()),
            thumbnail: Some("frame".into()),
            set_video_id: Some("row".into()),
            is_video: true,
            ..Default::default()
        };
        assert!(lists_a_video(&row));
        assert!(!lists_a_video(&innertube::SongItem { queued: true, ..row.clone() }));
        let song = innertube::SongItem {
            video_id: "audio".into(),
            title: "Paper Boats".into(),
            album: Some("Harbour".into()),
            duration: Some("3:20".into()),
            thumbnail: Some("cover".into()),
            ..Default::default()
        };
        take_song(&mut row, &song);
        assert_eq!((row.video_id.as_str(), row.title.as_str()), ("audio", "Paper Boats"));
        assert_eq!(
            (row.duration.as_deref(), row.album.as_deref()),
            (Some("3:20"), Some("Harbour"))
        );
        assert_eq!(row.thumbnail.as_deref(), Some("cover"));
        assert_eq!(row.set_video_id.as_deref(), Some("row"), "still that row of the list");
        // Back on the video by the listener's own switch, the row is left alone.
        assert!(swap_version(&mut row));
        assert_eq!((row.video_id.as_str(), row.thumbnail.as_deref()), ("video", Some("frame")));
        assert!(row.is_video && !lists_a_video(&row));
    }

    #[test]
    fn swap_version_goes_both_ways() {
        let mut it = innertube::SongItem {
            video_id: "audio".into(),
            counterpart: Some("video".into()),
            thumbnail: Some("cover".into()),
            counterpart_thumbnail: Some("frame".into()),
            counterpart_segments: vec![seg(0, 5477, 484451)],
            ..Default::default()
        };
        assert!(swap_version(&mut it));
        assert_eq!((it.video_id.as_str(), it.counterpart.as_deref()), ("video", Some("audio")));
        assert!(it.is_video);
        assert_eq!(it.thumbnail.as_deref(), Some("frame"));
        assert_eq!(it.counterpart_segments, [seg(5477, 0, 484451)]);
        assert!(swap_version(&mut it));
        assert_eq!((it.video_id.as_str(), it.counterpart.as_deref()), ("audio", Some("video")));
        assert!(!it.is_video);
        assert_eq!(it.thumbnail.as_deref(), Some("cover"));
        assert_eq!(it.counterpart_segments, [seg(0, 5477, 484451)]);
        // An album row knows no art for its twin: it keeps its own rather than losing it.
        let mut album = innertube::SongItem {
            video_id: "audio".into(),
            counterpart: Some("video".into()),
            thumbnail: Some("cover".into()),
            ..Default::default()
        };
        assert!(swap_version(&mut album));
        assert_eq!(album.thumbnail.as_deref(), Some("cover"));
        // Nothing to switch to: the row is left exactly as it was.
        let mut lone = innertube::SongItem { video_id: "a".into(), ..Default::default() };
        assert!(!swap_version(&mut lone));
        assert_eq!(lone.video_id, "a");
    }

    #[test]
    fn a_radio_on_a_music_video_finds_its_row_and_plays_it_when_asked() {
        let song = |id: &str, twin: Option<&str>| innertube::SongItem {
            video_id: id.into(),
            counterpart: twin.map(Into::into),
            duration: Some("3:49".into()),
            ..Default::default()
        };
        let page = || vec![song("other", None), song("song", Some("video"))];

        // An ordinary radio stays on the song YouTube answered with.
        let mut items = page();
        assert_eq!(seed_row(&mut items, "video", false), Some(1));
        assert_eq!(items[1].video_id, "song");

        // Asked for as itself, the video plays, and the song is its other version.
        assert_eq!(seed_row(&mut items, "video", true), Some(1));
        assert_eq!((items[1].video_id.as_str(), items[1].is_video), ("video", true));
        assert_eq!((items[1].counterpart.as_deref(), &items[1].duration), (Some("song"), &None));

        // The row itself is there: nothing to turn.
        let mut items = page();
        assert_eq!(seed_row(&mut items, "song", true), Some(1));
        assert_eq!(items[1].video_id, "song");
        assert_eq!(seed_row(&mut items, "gone", true), None);
    }

    fn seg(start_ms: i64, twin_start_ms: i64, duration_ms: i64) -> innertube::Segment {
        innertube::Segment { start_ms, twin_start_ms, duration_ms }
    }

    // The Mirrors pair from #520: the song starts 5.477 s into the video.
    #[test]
    fn a_switch_lands_on_the_same_moment_of_the_other_version() {
        let video = [seg(5477, 0, 484451)];
        let song = [seg(0, 5477, 484451)];
        assert_eq!(twin_position(100.0, &video), 94.523);
        assert_eq!(twin_position(94.523, &song), 100.0); // and back
        assert_eq!(twin_position(3.0, &video), 0.0); // still in the intro: the song's start
        assert_eq!(twin_position(42.0, &[]), 42.0); // no segmentMap: the same timestamp
    }

    // "Locked Away" from #535: the video breaks between 1:49.1 and 2:03.6, so a switch after the
    // break is 14.5 s further along than the intro alone says.
    #[test]
    fn a_switch_maps_through_every_segment() {
        let song = [seg(0, 22698, 86438), seg(86439, 123644, 141061)];
        let video = [seg(22698, 0, 86438), seg(123644, 86439, 141061)];
        assert_eq!(twin_position(60.0, &song), 82.698);
        assert_eq!(twin_position(150.0, &song), 187.205); // the first segment alone: 172.698
        assert_eq!(twin_position(187.205, &video), 150.0);
        assert_eq!(twin_position(10.0, &video), 0.0); // the intro: the song's start
        assert_eq!(twin_position(115.0, &video), 86.439); // the break: where the song picks up
        assert_eq!(twin_position(265.5, &video), 227.5); // the outro: the song's end
    }

    // A song a linked phone starts crosses as id, title, artist and cover (`listen_protocol::Track`),
    // so the player had no album line and nothing to click. The `/next` row gives them back.
    #[test]
    fn a_song_from_a_linked_phone_gets_its_album_and_links() {
        let text = |s: &str| Some(s.to_owned());
        let from = innertube::SongItem {
            video_id: "wTR_tymnbac".into(),
            artists: "R. City".into(),
            artist_id: text("UC6Ilv4j2Gbnz5LXmn3QgzGA"),
            artist_runs: vec![innertube::models::metadata::ArtistRun {
                text: "R. City".into(),
                id: text("UC6Ilv4j2Gbnz5LXmn3QgzGA"),
            }],
            album: text("What Dreams Are Made Of"),
            album_id: text("MPREb_ZXGTJbnoFA2"),
            year: text("2015"),
            ..Default::default()
        };
        let mut row = track_to_song(&listen_protocol::Track {
            id: "wTR_tymnbac".into(),
            title: "Locked Away".into(),
            artist: "R. City".into(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        });
        assert!(adopt_details(&mut row, &from));
        assert_eq!(
            (&row.album, &row.album_id, &row.year),
            (&from.album, &from.album_id, &from.year)
        );
        assert_eq!(row.artist_id, from.artist_id);
        assert_eq!(row.artist_runs, from.artist_runs);
        assert!(!adopt_details(&mut row, &from), "nothing left to learn");
        // What a row already knows stays: a re-release answers with another album.
        let other = innertube::SongItem { album: text("Other"), ..Default::default() };
        assert!(!adopt_details(&mut row, &other));
        assert_eq!(row.album, from.album);
    }

    #[test]
    fn a_twin_is_adopted_only_by_a_row_without_one() {
        let twin = innertube::SongItem {
            video_id: "v".into(),
            counterpart: Some("s".into()),
            counterpart_thumbnail: Some("cover".into()),
            counterpart_segments: vec![seg(5477, 0, 484451)],
            ..Default::default()
        };
        let mut row = innertube::SongItem { video_id: "v".into(), ..Default::default() };
        assert!(adopt_twin(&mut row, &twin));
        assert_eq!(row.counterpart_thumbnail.as_deref(), Some("cover"));
        assert_eq!(row.counterpart_segments, [seg(5477, 0, 484451)]);
        // A row that already knows its twin (an album swap, an earlier answer) keeps it.
        assert!(!adopt_twin(&mut row, &innertube::SongItem::default()));
        let other = innertube::SongItem { counterpart: Some("x".into()), ..Default::default() };
        assert!(!adopt_twin(&mut row, &other));
        assert_eq!(row.counterpart.as_deref(), Some("s"));
        // An album row knows its twin from the album page, without art or segments: the same
        // twin fills them in, once.
        let mut album = innertube::SongItem {
            video_id: "v".into(),
            counterpart: Some("s".into()),
            ..Default::default()
        };
        assert!(adopt_twin(&mut album, &twin));
        assert_eq!(album.counterpart_thumbnail.as_deref(), Some("cover"));
        assert_eq!(album.counterpart_segments, [seg(5477, 0, 484451)]);
        assert!(!adopt_twin(&mut album, &twin));
    }

    // #542: the reporter's two-entry playlist. Zoo's entry reached the queue as the song, which the
    // bare `/next` paired with its main video; The Fox's as the video the playlist holds, which
    // nothing paired. The playlist's pairs win, whichever side the row is on.
    #[test]
    fn a_playlist_twin_replaces_the_bare_one_from_either_side() {
        let pair = |song: &str, video: &str| innertube::SongItem {
            video_id: song.into(),
            thumbnail: Some(format!("{song}-cover")),
            counterpart: Some(video.into()),
            counterpart_thumbnail: Some(format!("{video}-frame")),
            ..Default::default()
        };
        let pairs = [pair("zoo", "zoo-playlist-video"), pair("fox", "fox-video")];
        let mut rows = [
            innertube::SongItem {
                counterpart: Some("zoo-main-video".into()),
                counterpart_thumbnail: Some("main-frame".into()),
                counterpart_segments: vec![seg(0, 5000, 1000)],
                ..pair("zoo", "zoo-main-video")
            },
            innertube::SongItem {
                video_id: "fox-video".into(),
                is_video: true,
                ..Default::default()
            },
            innertube::SongItem { video_id: "elsewhere".into(), ..Default::default() },
        ];
        assert!(adopt_playlist_twins(rows.iter_mut(), &pairs));
        assert_eq!(rows[0].counterpart.as_deref(), Some("zoo-playlist-video"));
        assert_eq!(rows[0].counterpart_thumbnail.as_deref(), Some("zoo-playlist-video-frame"));
        assert!(rows[0].counterpart_segments.is_empty(), "the old video's segments went with it");
        assert_eq!(rows[1].counterpart.as_deref(), Some("fox"));
        assert_eq!(rows[1].counterpart_thumbnail.as_deref(), Some("fox-cover"));
        assert_eq!(rows[2].counterpart, None);
        // A second answer with the same pairs changes nothing.
        assert!(!adopt_playlist_twins(rows.iter_mut(), &pairs));
    }

    #[test]
    fn only_a_youtube_playlist_is_asked_for_its_twins() {
        assert_eq!(playlist_context(Some("VLPLCruHskPLraU")).as_deref(), Some("PLCruHskPLraU"));
        assert_eq!(playlist_context(Some("LM")).as_deref(), Some("LM"));
        assert_eq!(playlist_context(Some("VLRDCLAK5uy_x")), None);
        assert_eq!(playlist_context(Some("OLAK5uy_album")), None);
        assert_eq!(playlist_context(Some(&format!("{LOCAL_PLAYLIST_PREFIX}1"))), None);
        assert_eq!(playlist_context(None), None);
    }

    // A video that reorders the song's parts would swap into segments out of order.
    #[test]
    fn swapped_segments_stay_in_order() {
        let mut it = innertube::SongItem {
            video_id: "v".into(),
            counterpart: Some("s".into()),
            counterpart_segments: vec![seg(0, 50000, 10000), seg(20000, 0, 10000)],
            ..Default::default()
        };
        assert!(swap_version(&mut it));
        assert_eq!(it.counterpart_segments, [seg(0, 20000, 10000), seg(50000, 0, 10000)]);
    }

    #[test]
    fn prefer_version_only_moves_rows_off_the_wanted_side() {
        let mut it = innertube::SongItem {
            video_id: "audio".into(),
            counterpart: Some("video".into()),
            ..Default::default()
        };
        assert!(!prefer_version(&mut it, false));
        assert!(prefer_version(&mut it, true));
        assert_eq!(it.video_id, "video");
        assert!(!prefer_version(&mut it, true));
        assert!(prefer_version(&mut it, false));
        assert_eq!(it.video_id, "audio");
        // A music video with nothing to switch to stays a video.
        let mut lone =
            innertube::SongItem { video_id: "v".into(), is_video: true, ..Default::default() };
        assert!(!prefer_version(&mut lone, false));
    }

    #[test]
    fn a_cached_video_url_lives_then_expires() {
        let mut map = VideoUrls::new();
        let t0 = 1_700_000_000;
        put_url(&mut map, "abc", "https://example.invalid/v".into(), t0);
        assert_eq!(get_url(&map, "abc", t0 + 60).as_deref(), Some("https://example.invalid/v"));
        assert_eq!(get_url(&map, "abc", t0 + 5 * 60 * 60), None, "past the TTL, must miss");
        assert_eq!(get_url(&map, "nope", t0).as_deref(), None);
    }

    /// The play threshold decides whether a play ever reaches YouTube's history or On Repeat, and
    /// the two ends are the ones that bite: a track whose duration mpv hasn't reported yet must not
    /// count instantly, and a long track must not need half an hour.
    #[test]
    fn a_play_counts_halfway_in_or_at_thirty_seconds() {
        assert_eq!(history_threshold(0.0), 30.0, "unknown duration falls back to the full 30s");
        assert_eq!(history_threshold(40.0), 20.0, "short track: halfway");
        assert_eq!(history_threshold(600.0), 30.0, "long track: capped, not five minutes");
    }

    /// The cap is a clear, not an eviction, so the ninth insert leaves exactly one entry.
    #[test]
    fn the_video_url_map_clears_at_its_cap() {
        let mut map = VideoUrls::new();
        for i in 0..9 {
            put_url(&mut map, &format!("id{i}"), "u".into(), 0);
        }
        assert_eq!(map.len(), 1);
        assert!(get_url(&map, "id8", 0).is_some(), "the newest insert survives the clear");
    }

    #[test]
    fn remote_list_keeps_the_tapped_row_and_drops_local_files() {
        let row = |id: &str| innertube::SongItem { video_id: id.into(), ..Default::default() };
        let items = vec![row("aaaaaaaaaaa"), row("/music/x.flac"), row("bbbbbbbbbbb")];
        let (tracks, start) = remote_list(&items, Some(2));
        let ids: Vec<_> = tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        assert_eq!(start, Some(1));
        // A long list goes as a window around the tap, which keeps its place in it.
        let many: Vec<_> = (0..1200).map(|i| row(&format!("{i:011}"))).collect();
        let (tracks, start) = remote_list(&many, Some(1000));
        assert_eq!(tracks.len(), 500);
        assert_eq!(tracks[start.unwrap()].id, format!("{:011}", 1000));
        let (tracks, start) = remote_list(&many, None);
        assert_eq!((tracks[0].id.as_str(), start), ("00000000000", None));
    }

    #[test]
    fn queue_fingerprint_tracks_the_rows_not_their_metadata() {
        let row = |id: &str| innertube::SongItem { video_id: id.into(), ..Default::default() };
        let a = vec![row("a"), row("b"), row("c")];
        // Same rows in the same order: the UI already has them.
        assert_eq!(queue_fingerprint(&a), queue_fingerprint(&[row("a"), row("b"), row("c")]));
        // A reorder, an append and a removal all have to be visible.
        assert_ne!(queue_fingerprint(&a), queue_fingerprint(&[row("a"), row("c"), row("b")]));
        assert_ne!(queue_fingerprint(&a), queue_fingerprint(&[row("a"), row("b")]));
        assert_ne!(
            queue_fingerprint(&a),
            queue_fingerprint(&[row("a"), row("b"), row("c"), row("d")])
        );
        // A metadata repair on an existing row does not: it rides on the index event instead.
        let mut patched = a.clone();
        patched[0].duration = Some("3:11".into());
        assert_eq!(queue_fingerprint(&a), queue_fingerprint(&patched));
        // `restore_queue` compares these as strings off disk, not as numbers, so the string form
        // has to discriminate as well as the hash does: a stamp that matched everything would
        // silently re-open the wrong-track gap the stamp exists to close.
        assert_ne!(
            queue_fingerprint(&a).to_string(),
            queue_fingerprint(&[row("a"), row("b")]).to_string()
        );
    }

    // `move_in_queue` can drag one occurrence of a repeated videoId past the other (a track queued
    // twice from two different playlists, say). The panel tells the two rows apart by the fields
    // that differ between them, not by videoId alone, so the fingerprint has to as well: otherwise
    // the swap is invisible, `emit_queue` stays on the small `queue-index` event, and the drag
    // looks like it did nothing.
    #[test]
    fn queue_fingerprint_distinguishes_same_video_id_rows_by_queue_metadata() {
        let row = |queued_from: Option<&str>| innertube::SongItem {
            video_id: "x".into(),
            queued_from: queued_from.map(Into::into),
            ..Default::default()
        };
        let a = vec![row(Some("Chill Mix")), row(None)];
        let b = vec![row(None), row(Some("Chill Mix"))];
        assert_ne!(queue_fingerprint(&a), queue_fingerprint(&b));

        // Same story for `set_video_id`, the other field that tells apart two occurrences of the
        // same videoId (one came from a playlist page, so it carries a playlistSetVideoId; a
        // second copy queued manually doesn't).
        let row2 = |set_video_id: Option<&str>| innertube::SongItem {
            video_id: "x".into(),
            set_video_id: set_video_id.map(Into::into),
            ..Default::default()
        };
        let c = vec![row2(Some("1")), row2(Some("2"))];
        let d = vec![row2(Some("2")), row2(Some("1"))];
        assert_ne!(queue_fingerprint(&c), queue_fingerprint(&d));
    }

    // `shuffle_upcoming` only reorders rows after `current`, so toggling shuffle while the last
    // track is playing leaves `items` byte-identical: the rows-only `queue_fingerprint` can't see
    // it, and `persist_queue`'s dirty check has to cover the rest of what `queue_json` stores or
    // the toggle is lost across a restart.
    // `queue_index.fp` on disk was written by the fingerprint before `suggested` existed. A queue
    // with no suggestion in it has to hash exactly as it did then, or the first launch after the
    // update restores a stale pointer.
    #[test]
    fn queue_fingerprint_is_unchanged_for_queues_saved_before_dynamic_shuffle() {
        use std::hash::{Hash, Hasher};
        let items = vec![
            song("a", None),
            innertube::SongItem {
                autoplay: true,
                queued_from: Some("x".into()),
                ..song("b", None)
            },
        ];
        let mut h = std::collections::hash_map::DefaultHasher::new();
        items.len().hash(&mut h);
        for i in &items {
            i.video_id.hash(&mut h);
            i.set_video_id.hash(&mut h);
            i.queued.hash(&mut h);
            i.queued_end.hash(&mut h);
            i.queued_from.hash(&mut h);
            i.queued_by.hash(&mut h);
            i.autoplay.hash(&mut h);
        }
        assert_eq!(queue_fingerprint(&items), h.finish());
        let flagged =
            vec![items[0].clone(), innertube::SongItem { suggested: true, ..items[1].clone() }];
        assert_ne!(queue_fingerprint(&items), queue_fingerprint(&flagged));
    }

    #[test]
    fn persist_fingerprint_changes_when_shuffle_toggles_with_identical_items() {
        let mut q = QueueState {
            items: vec![innertube::SongItem { video_id: "a".into(), ..Default::default() }],
            ..QueueState::default()
        };
        let off = persist_fingerprint(&q);
        q.shuffle_orig = Some(q.items.clone());
        let on = persist_fingerprint(&q);
        assert_ne!(off, on);
        // On to dynamic moves no row until the suggestions land, and must still be written.
        q.dynamic = true;
        assert_ne!(on, persist_fingerprint(&q));
    }

    #[test]
    fn durations_round_trip_past_an_hour() {
        assert_eq!(format_duration(191_000), "3:11");
        assert_eq!(format_duration(5_468_000), "1:31:08");
        // The parser is the inverse for both shapes (queue rows persist the string).
        assert_eq!(parse_duration_ms(Some("1:31:08")), 5_468_000);
        assert_eq!(parse_duration_ms(Some("3:11")), 191_000);
    }
    use std::collections::HashSet;

    // `by.is_some()` (a named guest/host add) and a nameless solo add are both manual adds:
    // the `queued` marker is what forms the FIFO block, not the name.
    fn song(id: &str, by: Option<&str>) -> innertube::SongItem {
        innertube::SongItem {
            video_id: id.into(),
            title: id.into(),
            queued: by.is_some(),
            queued_by: by.map(Into::into),
            ..Default::default()
        }
    }

    /// #1103: Preview pressed twice before the first press got its turn left the listener with the
    /// editor's slow speed as their own.
    #[tokio::test]
    async fn the_lyric_editors_tempo_never_becomes_the_listeners() {
        let st =
            crate::boot::tests::app_state(super::InnerTube::new(Default::default(), None).unwrap());
        let speed = || st.player.playback_params().0;
        st.set_playback_params(1.25, 0, Default::default()).await.unwrap();
        for (asked, heard) in [
            (vec![Some(0.5), None, Some(0.5)], 0.5),
            (vec![None, Some(0.75)], 0.75),
            (vec![None], 1.25),
            (vec![Some(0.5), None], 1.25),
        ] {
            let calls: Vec<_> = asked.iter().map(|&s| st.hold_tempo(s)).collect();
            for call in calls.into_iter().rev() {
                call.await.unwrap();
            }
            assert_eq!(speed(), heard, "{asked:?}");
        }
        // With the editor shut the tempo is the listener's to change.
        st.set_playback_params(1.5, 0, Default::default()).await.unwrap();
        st.hold_tempo(None).await.unwrap();
        assert_eq!(speed(), 1.5);
        // A broadcast plays at 1x, and leaving the editor does not speed it up again.
        st.hold_tempo(Some(0.5)).await.unwrap();
        st.reset_tempo(true).await.unwrap();
        st.hold_tempo(None).await.unwrap();
        assert_eq!(speed(), 1.0);
    }

    /// The song moves here from a linked phone with the phone's repeat; a phone that never said
    /// leaves ours alone.
    #[tokio::test]
    async fn continue_here_brings_the_other_devices_repeat() {
        use super::RepeatMode::{self, All, Off, One};
        use listen_protocol::{LinkStatus, RoomState, ServerMessage, Track};
        for (theirs, ours, then) in [
            (Some("one"), Off, One),
            (Some("all"), One, All),
            (Some("off"), One, Off),
            (Some(""), One, One),
            (None, All, All),
        ] {
            let st = crate::boot::tests::app_state(
                super::InnerTube::new(Default::default(), None).unwrap(),
            );
            let row = crate::db::CachedStream {
                url: "http://127.0.0.1:9/a.opus".into(),
                itag: 251,
                expires_at: i64::MAX,
                loudness_db: None,
                is_video: Some(false),
                is_episode: Some(false),
                ping_url: None,
                ping_client: None,
                client: None,
                watchtime_url: None,
                artists: None,
                subtitles: None,
            };
            st.db.put_stream("phoneSong01", &row, 0);
            st.db.set_setting("autoplay", "false");
            st.queue.lock().await.repeat = ours;
            let track = Track {
                id: "phoneSong01".into(),
                title: "t".into(),
                artist: "a".into(),
                thumbnail: None,
                duration_ms: 200_000,
                queued_by: None,
            };
            let status = LinkStatus { repeat: theirs.unwrap_or("").into(), ..Default::default() };
            st.link.handle(ServerMessage::LinkJoined {
                state: RoomState {
                    host_id: "phone".into(),
                    current_track: Some(track),
                    is_playing: true,
                    ..Default::default()
                },
                status: theirs.map(|_| serde_json::to_value(status).unwrap()),
            });
            st.link_continue_here().await;
            let q = st.queue.lock().await;
            assert_eq!(q.items.len(), 1, "{theirs:?}: it moved here");
            let repeat: RepeatMode = q.repeat;
            assert_eq!(repeat, then, "{theirs:?} over {ours:?}");
        }
    }

    /// A shuffle waits for its first song before it touches the queue. What was asked for last
    /// plays, whichever song comes in first.
    #[tokio::test]
    async fn the_last_thing_asked_for_plays_while_a_shuffle_waits() {
        use crate::boot::tests::{app_state, Server};
        const SOON: std::time::Duration = std::time::Duration::from_secs(5);
        const TOKEN: &str = "4qmFsgKHARIkVkxQTDVkRHg2ODFUNGJSN1pGMUl1V3pPdjFvbWxSYkU3UGlKGjplaDVRVkRwRFIyTnBSVVJCTTFGVlJrWlNWVlV3VWxWRmVFNXJSa1JSZWtXU0FRTUl1Z1R3QVFBJTNEmgIiUEw1ZER4NjgxVDRiUjdaRjFJdVd6T3Yxb21sUmJFN1BpSg%3D%3D";
        for meanwhile in ["older answer first", "newer answer first", "a song", "a room"] {
            let server = Server::start().await;
            let st = app_state(server.client());
            // A file that is gone: what plays never gets as far as asking YouTube for a stream.
            let gone = || song("LOCAL:/nowhere/a.mp3", None);
            let shuffle = |list: &str| {
                let (st, id) = (st.clone(), Some(list.to_owned()));
                // So long that the first song is all but surely not on the page that is here.
                let rest = Some(super::Rest { token: TOKEN.into(), total: 1 << 40 });
                tokio::spawn(async move {
                    st.play_tracks(vec![gone()], None, id, None, true, rest, None).await
                })
            };
            let mut waiting = vec![(shuffle("A"), server.next(SOON).await.expect("A's song"))];
            let plays = match meanwhile {
                "a song" => {
                    st.play_song(gone()).await;
                    None
                }
                "a room" => {
                    st.lt.be_a_guest().await;
                    None
                }
                _ => {
                    waiting.push((shuffle("B"), server.next(SOON).await.expect("B's song")));
                    Some("B")
                }
            };
            if meanwhile == "newer answer first" {
                waiting.reverse();
            }
            for (asked, request) in waiting {
                request.answer(200, "{}").await;
                asked.await.unwrap();
            }
            assert_eq!(st.queue.lock().await.source_id.as_deref(), plays, "{meanwhile}");
        }
    }

    /// #603: a guest counts the rows it was sent, so a local file in the host's queue is skipped,
    /// and an id that moved is found where it went.
    #[test]
    fn a_guest_row_is_counted_as_the_guest_sees_it() {
        let q: Vec<_> =
            ["aaaaaaaaaaa", "bbbbbbbbbbb", "LOCAL:/x.mp3", "ccccccccccc", "ddddddddddd"]
                .into_iter()
                .map(|id| song(id, None))
                .collect();
        // The guest's queue: b (playing), c, d.
        assert_eq!(guest_row(&q, 1, 0, Some("bbbbbbbbbbb")), Some(1));
        assert_eq!(guest_row(&q, 1, 1, Some("ccccccccccc")), Some(3));
        assert_eq!(guest_row(&q, 1, 2, None), Some(4));
        assert_eq!(guest_row(&q, 1, 3, None), None);
        // A Remove that crossed a reorder: the id wins over the place.
        assert_eq!(guest_row(&q, 1, 1, Some("ddddddddddd")), Some(4));
        // Gone from the queue, or only in the history: nothing.
        assert_eq!(guest_row(&q, 1, 1, Some("zzzzzzzzzzz")), None);
        assert_eq!(guest_row(&q, 1, 1, Some("aaaaaaaaaaa")), None);
        // A row the guest saw play (#971).
        assert_eq!(guest_row(&q, 1, 0, Some("aaaaaaaaaaa")), Some(0));
    }

    /// #971: what played stays above the host's new track, once each.
    #[test]
    fn a_guest_keeps_what_played_in_the_room() {
        let after = |rows: &str, current: usize, track: &str, upcoming: &str| {
            let mut items: Vec<_> = rows.split_terminator(' ').map(|id| song(id, None)).collect();
            let next: Vec<_> = upcoming
                .split_terminator(' ')
                .map(|id| super::song_to_track(&song(id, None)))
                .collect();
            super::room_history(&mut items, current, track, &next);
            items.iter().map(|i| i.video_id.as_str()).collect::<Vec<_>>().join(" ")
        };
        // Joining: nothing yet. Then on, and on past a row.
        assert_eq!(after("", 0, "a", "b c"), "");
        assert_eq!(after("a b c", 0, "b", "c"), "a");
        assert_eq!(after("a b c d", 1, "d", ""), "a b");
        // The same track loaded again.
        assert_eq!(after("a b c", 1, "b", "c"), "a");
        // Back to the one before, to the first, and the queue starting over.
        assert_eq!(after("a b c", 1, "a", "b c"), "");
        assert_eq!(after("a b c d", 2, "b", "c d"), "a");
        assert_eq!(after("a b c", 2, "a", "b c"), "");
        // A song the queue holds twice, reached going forward.
        assert_eq!(after("a b a c", 1, "a", "c"), "a b");
        // Back further than the host sends ahead.
        let ids: Vec<_> = (0..70).map(|i| i.to_string()).collect();
        assert_eq!(after(&ids.join(" "), 65, "2", &ids[3..53].join(" ")), "0 1");
    }

    #[test]
    fn joining_on_the_same_song_leaves_nothing_of_the_own_queue_behind() {
        let mut q = super::QueueState {
            items: vec![song("a", None), song("b", None)],
            shuffle_orig: Some(vec![song("b", None), song("a", None)]),
            dynamic: true,
            radio: true,
            radio_seed: Some("RDAMPLx".into()),
            source_name: Some("Mine".into()),
            source_id: Some("PLx".into()),
            lookahead_loaded: Some(1),
            ..Default::default()
        };
        assert!(q.leave_own_context(), "the player still holds the next one");
        assert!(q.shuffle_orig.is_none() && !q.dynamic && !q.radio && q.radio_seed.is_none());
        assert!(q.source_name.is_none() && q.source_id.is_none() && q.epoch == 1);
        assert!(!q.leave_own_context());
    }

    #[test]
    fn the_same_song_again_is_a_new_play_only_from_its_start() {
        use super::starts_over;
        assert!(starts_over(0.0, 180_000.0), "repeat");
        assert!(starts_over(4_000.0, 60_000.0), "heard of a little late");
        assert!(!starts_over(61_000.0, 60_000.0), "somebody came in");
        assert!(!starts_over(1_000.0, 0.0), "just joined, or told twice");
        assert!(!starts_over(3_000.0, 8_000.0), "a guest a little ahead");
    }

    /// The repair every entry path goes through. Covers the two shapes that reached Last.fm as an
    /// artist name: nothing at all (album rows), and a whole display subtitle (song cards, and rows
    /// replayed out of On Repeat that were recorded back when the card parser leaked one).
    #[test]
    fn player_response_repairs_a_missing_or_bogus_artist() {
        let with = |artists: &str, runs: Vec<&str>| innertube::SongItem {
            artists: artists.into(),
            artist_runs: runs
                .into_iter()
                .map(|t| innertube::models::metadata::ArtistRun {
                    text: t.into(),
                    id: Some("UCstale".into()),
                })
                .collect(),
            ..song("v", None)
        };

        // No artist (an album track) → YouTube's own author.
        let mut it = with("", vec![]);
        backfill_metadata(&mut it, None, Some("Delara"), None, None, None);
        assert_eq!(it.artists, "Delara");

        // A display subtitle that was parsed as the artist → replaced, and the links that pointed
        // at the old text go with it (the UI renders runs instead of `artists` when they exist).
        for bogus in [
            "Miley Cyrus • Plastic Hearts • 2020",
            "late night slow • 29M views",
            "Song • Dua Lipa",
        ] {
            let mut it = with(bogus, vec![bogus]);
            backfill_metadata(&mut it, None, Some("Dua Lipa"), None, None, None);
            assert_eq!(it.artists, "Dua Lipa", "{bogus} should have been replaced");
            assert!(it.artist_runs.is_empty(), "{bogus}: stale links must not survive the swap");
        }

        // A real artist line is never second-guessed, links included. Collabs use "&" and ",".
        let mut it = with("Nicki Minaj, Ice Spice & Aqua", vec!["Nicki Minaj", " & ", "Aqua"]);
        backfill_metadata(&mut it, None, Some("Nicki Minaj"), None, None, None);
        assert_eq!(it.artists, "Nicki Minaj, Ice Spice & Aqua");
        assert_eq!(it.artist_runs.len(), 3);

        // Nothing to repair with (rustypipe served the stream, or /player had no author) → as-is.
        for author in [None, Some(""), Some("   ")] {
            let mut it = with("", vec![]);
            backfill_metadata(&mut it, None, author, None, None, None);
            assert_eq!(it.artists, "");
        }
    }

    #[test]
    fn player_response_fills_only_a_missing_duration() {
        let mut it = song("v", None);
        backfill_metadata(&mut it, Some("191"), None, None, None, None);
        assert_eq!(it.duration.as_deref(), Some("3:11"));
        // A duration the row already carried wins: it's the length of the cut YouTube listed.
        let mut it = innertube::SongItem { duration: Some("3:02".into()), ..song("v", None) };
        backfill_metadata(&mut it, Some("191"), None, None, None, None);
        assert_eq!(it.duration.as_deref(), Some("3:02"));
        // Junk from the player response can't blank an existing one.
        let mut it = song("v", None);
        backfill_metadata(&mut it, Some("not-a-number"), None, None, None, None);
        assert_eq!(it.duration, None);
    }

    #[test]
    fn player_response_fills_only_a_missing_cover() {
        let mut it = song("v", None);
        backfill_metadata(&mut it, None, None, None, None, Some("https://lh3/p=w544-h544"));
        assert_eq!(it.thumbnail.as_deref(), Some("https://lh3/p=w544-h544"));
        // The row's own cover is the one the list showed: it stays.
        backfill_metadata(&mut it, None, None, None, None, Some("https://other"));
        assert_eq!(it.thumbnail.as_deref(), Some("https://lh3/p=w544-h544"));
    }

    /// The player view's music-video mode reads this flag, and the rows that reach it are only as
    /// good as the parse that built them: a card played from a shelf carries no flag at all, and an
    /// album row keeps a `true` after being swapped to its audio id. `/player` settles both ways.
    #[test]
    fn player_response_settles_whether_the_track_is_a_video() {
        let mut it = song("v", None);
        backfill_metadata(&mut it, None, None, Some(true), None, None);
        assert!(it.is_video);
        // A stale `true` on what YouTube calls an audio track is cleared, not kept: video mode on
        // an art track shows a still image, which is worse than the artwork it replaced.
        backfill_metadata(&mut it, None, None, Some(false), None, None);
        assert!(!it.is_video);
        // Nothing said (rustypipe, or a cached URL) → whatever the row already claimed stands.
        it.is_video = true;
        backfill_metadata(&mut it, None, None, None, None, None);
        assert!(it.is_video);
        // The podcast flag (#500) on the same terms: an episode row stays one when nothing was said.
        it.is_episode = true;
        backfill_metadata(&mut it, None, None, None, None, None);
        assert!(it.is_episode);
        backfill_metadata(&mut it, None, None, None, Some(false), None);
        assert!(!it.is_episode);
    }

    /// The trim is what keeps an endless radio session from growing the queue (and every emit and
    /// every persisted blob with it) forever. Indices are what it can break, so assert on video ids.
    #[test]
    fn trim_played_keeps_the_history_bounded() {
        let mut items: Vec<_> = (0..300).map(|i| song(&format!("s{i}"), None)).collect();

        // Nothing to drop while the played run is still within the cap.
        let mut short = items[..150].to_vec();
        assert_eq!(trim_played(&mut short, 150, KEEP_PLAYED), 0);
        assert_eq!(short.len(), 150);
        assert_eq!(trim_played(&mut Vec::new(), 0, KEEP_PLAYED), 0);

        // Past the cap: exactly the excess goes, and the playing row is still the playing row.
        let current = 250;
        let playing = items[current].video_id.clone();
        let dropped = trim_played(&mut items, current, KEEP_PLAYED);
        assert_eq!(dropped, 50);
        assert_eq!(items.len(), 250);
        assert_eq!(items[current - dropped].video_id, playing);

        // An endless radio: append a batch, advance through it, trim. Bounded, not 600-and-rising.
        let mut items = vec![song("seed", None)];
        let mut current = 0;
        for hop in 0..30 {
            items.extend((0..20).map(|i| song(&format!("h{hop}-{i}"), None)));
            current += 20;
            let playing = items[current].video_id.clone();
            current -= trim_played(&mut items, current, KEEP_PLAYED);
            assert_eq!(items[current].video_id, playing);
            assert!(items.len() <= KEEP_PLAYED + 21, "grew to {}", items.len());
        }
    }

    // Autoplay switched off (or Clear queue): only what is still to come goes, and the pre-shuffle
    // snapshot loses the same tracks, or turning shuffle off would put them back.
    #[test]
    fn dropping_upcoming_keeps_history_and_the_shuffle_snapshot_in_step() {
        let auto = |id: &str| innertube::SongItem { autoplay: true, ..song(id, None) };
        let ids = |v: &[innertube::SongItem]| {
            v.iter().map(|i| i.video_id.as_str()).collect::<Vec<_>>().join(",")
        };
        let mut q = QueueState {
            items: vec![
                auto("played"),
                song("now", None),
                auto("r1"),
                song("a1", None),
                auto("r2"),
            ],
            current: 1,
            shuffle_orig: Some(vec![
                auto("played"),
                song("now", None),
                song("a1", None),
                auto("r1"),
                auto("r2"),
            ]),
            ..Default::default()
        };
        assert!(retain_upcoming(&mut q, |i| !i.autoplay));
        assert_eq!(ids(&q.items), "played,now,a1");
        assert_eq!(ids(q.shuffle_orig.as_deref().unwrap()), "played,now,a1");
        assert_eq!(q.current, 1);
        assert!(!retain_upcoming(&mut q, |i| !i.autoplay), "nothing left to drop");
    }

    #[test]
    fn guest_adds_stack_fifo_after_current() {
        let solo = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        // Host playlist [A*, B, C] (playing A): manual add goes right after current, not the end.
        let items = vec![song("a", None), song("b", None), song("c", None)];
        assert_eq!(guest_insert_index(&items, 0), 1);
        // A guest track already up next → the new one queues behind it (FIFO), before B.
        let items = vec![song("a", None), song("g1", Some("kim")), song("b", None)];
        assert_eq!(guest_insert_index(&items, 0), 2);
        // Solo adds (no name, `queued`) form the same FIFO block: the next add lands behind them.
        let items = vec![song("a", None), solo("s1"), song("b", None)];
        assert_eq!(guest_insert_index(&items, 0), 2);
        // Current is the last item → append.
        let items = vec![song("a", None)];
        assert_eq!(guest_insert_index(&items, 0), 1);
        // Empty queue (nothing playing yet) → index 0… clamped, no panic.
        assert_eq!(guest_insert_index(&[], 0), 0);
    }

    // "Start radio" on the song that's already playing: the track keeps playing, the tail is
    // replaced, and the manual adds the user made are not collateral damage (Metrolist drops them).
    #[test]
    fn clearing_the_queue_keeps_it_for_back_to() {
        let mut q = QueueState {
            items: vec![song("done", None), song("now", None), song("mine", Some("me"))],
            current: 1,
            source_name: Some("Mix".into()),
            repeat: RepeatMode::All,
            shuffle_orig: Some(vec![song("now", None)]),
            dynamic: true,
            ..QueueState::default()
        };
        assert!(q.clear(42.0));
        assert!(q.items.is_empty());
        assert_eq!((q.current, q.source_name.as_deref()), (0, None));
        assert_eq!(q.repeat, RepeatMode::All, "the user's mode stays");
        assert!(q.shows_shuffle() && q.dynamic, "and so does shuffle");
        // Back to names the track that was playing, and puts the whole queue back there.
        assert_eq!(prev_track_title(&q), Some("now"));
        let prev = q.prev_context.take().unwrap();
        assert_eq!(prev.shuffle_orig.as_ref().map(Vec::len), Some(1), "Back to keeps the order");
        assert_eq!(q.restore_context(prev), ("now".to_owned(), 42.0));
        assert_eq!((q.items.len(), q.current, q.source_name.as_deref()), (3, 1, Some("Mix")));
        // Nothing to clear: no context is made from an empty queue.
        let mut empty = QueueState::default();
        assert!(!empty.clear(0.0));
        assert!(empty.prev_context.is_none());
    }

    #[test]
    fn radio_replaces_the_tail_but_keeps_history_and_manual_adds() {
        let ids = |items: &[innertube::SongItem]| {
            items.iter().map(|i| i.video_id.clone()).collect::<Vec<_>>()
        };
        let mut q = QueueState {
            // played, playing, a manual add, then two tracks of the old context
            items: vec![
                song("done", None),
                song("now", None),
                song("mine", Some("me")),
                song("old1", None),
                song("old2", None),
            ],
            current: 1,
            ..QueueState::default()
        };
        // The radio's first page leads with the seed song — it must not be queued a second time.
        // Nor may it re-offer what's still in the queue (history, or the user's own adds). A track
        // from the replaced tail (`old1`) is fair game: it isn't in the queue any more.
        let page = vec![
            song("now", None),
            song("r1", None),
            song("done", None),
            song("mine", None),
            song("old1", None),
        ];
        splice_radio_into(&mut q, page, "RDAMVMnow".into(), Some("Now Radio".into()));

        assert_eq!(ids(&q.items), ["done", "now", "mine", "r1", "old1"]);
        assert_eq!(q.current, 1); // nothing moved under the playing track
        assert_eq!(q.radio_seed.as_deref(), Some("RDAMVMnow"));
        assert_eq!(q.source_name.as_deref(), Some("Now Radio"));
        // Radio tracks are the queue, not autoplay filler — no "Autoplay" divider under them.
        assert!(q.items.iter().all(|i| !i.autoplay));
    }

    #[test]
    fn radio_started_under_shuffle_stays_shuffled_and_restorable() {
        let mut items = vec![song("now", None)];
        let mut q = QueueState {
            shuffle_orig: Some(items.clone()),
            items: std::mem::take(&mut items),
            current: 0,
            ..QueueState::default()
        };
        let page: Vec<_> = (0..50).map(|i| song(&format!("r{i}"), None)).collect();
        splice_radio_into(&mut q, page, "RDAMVMnow".into(), None);

        assert_eq!(q.items[0].video_id, "now"); // the playing track never moves
                                                // Un-shuffle has the whole radio to restore, not just what was there before it started.
        let orig = q.shuffle_orig.as_ref().unwrap();
        assert_eq!(orig.len(), 51);
        let mut a: Vec<_> = orig.iter().map(|i| i.video_id.clone()).collect();
        let mut b: Vec<_> = q.items.iter().map(|i| i.video_id.clone()).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b); // nothing lost, nothing duplicated
    }

    #[test]
    fn media_controls_hear_only_what_they_cannot_count() {
        let mut last = super::MediaPush::new(true, 60.0, 1.0);
        last.at -= std::time::Duration::from_secs(2);
        assert!(!last.due(true, 62.0)); // two seconds on, as they counted
        assert!(last.due(false, 62.0)); // paused
        assert!(last.due(true, 90.0)); // a seek
        assert!(last.due(true, 60.0)); // a stall
        last.speed = 2.0;
        assert!(!last.due(true, 64.0));
        // Paused, nothing moves until a seek does it.
        last.playing = false;
        assert!(!last.due(false, 60.0));
        assert!(last.due(false, 62.0));
    }

    #[test]
    fn next_index_wraps_only_on_repeat_all() {
        assert_eq!(next_index(3, 2, RepeatMode::Off), None);
        assert_eq!(next_index(3, 2, RepeatMode::All), Some(0));
        assert_eq!(next_index(3, 2, RepeatMode::One), None); // mpv loops the file itself
        assert_eq!(next_index(3, 0, RepeatMode::Off), Some(1));
        assert_eq!(next_index(0, 0, RepeatMode::All), None);
        assert_eq!(next_index(1, 0, RepeatMode::All), Some(0)); // single-item wrap
    }

    // The background playlist walk: a page that lands mid-playback has to reach the *unplayed*
    // tail (otherwise "shuffle" only ever shuffles page 1), without moving the track already
    // handed to mpv for the gapless advance.
    #[test]
    fn appended_page_mixes_into_the_tail_but_leaves_the_primed_slot() {
        let ids = |items: &[innertube::SongItem]| {
            items.iter().map(|i| i.video_id.clone()).collect::<Vec<_>>()
        };
        let page = || (0..100).map(|i| song(&format!("p{i}"), None)).collect::<Vec<_>>();
        let mut tail_positions = Vec::new();

        for _ in 0..20 {
            let items = vec![song("a", None), song("b", None), song("c", None)];
            let mut q = QueueState {
                shuffle_orig: Some(items.clone()),
                items,
                current: 0,
                lookahead_loaded: Some(1), // "b" is already loaded into mpv
                ..QueueState::default()
            };
            append_page(&mut q, page(), true, false);

            assert_eq!(q.items.len(), 103);
            assert_eq!(q.items[0].video_id, "a"); // playing
            assert_eq!(q.items[1].video_id, "b"); // primed gapless slot, pinned
                                                  // Un-shuffle restores the whole playlist, including pages that arrived after playback
                                                  // started.
            assert_eq!(ids(q.shuffle_orig.as_ref().unwrap()).len(), 103);
            assert_eq!(ids(q.shuffle_orig.as_ref().unwrap())[..3], ["a", "b", "c"]);
            let mut sorted = ids(&q.items);
            sorted.sort();
            let mut expected = ids(q.shuffle_orig.as_ref().unwrap());
            expected.sort();
            assert_eq!(sorted, expected); // nothing lost, nothing duplicated

            tail_positions.push(q.items.iter().position(|i| i.video_id == "c").unwrap());
        }
        // Without the re-shuffle the page would sit behind "c" and it would land at index 2 every
        // time. (Staying at 2 in all 20 runs by chance is (1/101)^20.)
        assert!(tail_positions.iter().any(|&p| p != 2), "page was appended, not mixed in");
    }

    #[test]
    fn appended_page_keeps_order_when_shuffle_is_off() {
        let mut q = QueueState {
            items: vec![song("a", None), song("b", None)],
            current: 0,
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("c", None), song("d", None)], true, false);
        let ids: Vec<_> = q.items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d"]);
        assert!(q.shuffle_orig.is_none());
    }

    // The rest of an added playlist joins the block its first page went into — not the tail of the
    // queue, which is a different place entirely now that "Add to queue" inserts up front. Order
    // kept even under shuffle: the user queued that album, shuffle belongs to what's playing.
    #[test]
    fn appended_page_joins_the_add_to_queue_block_it_belongs_to() {
        // Two playlists added back to back at the tail, the first still being walked: its next
        // page goes behind its own rows, not behind the second one.
        let from = |id: &str, pl: &str| innertube::SongItem {
            queued_end: true,
            queued_from: Some(pl.into()),
            ..song(id, None)
        };
        let items = vec![song("a", None), song("b", None), from("x1", "X"), from("y1", "Y")];
        let mut q = QueueState {
            shuffle_orig: Some(items.clone()),
            items,
            current: 0,
            ..QueueState::default()
        };
        append_page(&mut q, vec![from("x2", "X"), from("x3", "X")], false, false);
        let ids: Vec<_> = q.items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "x1", "x2", "x3", "y1"]);
        // Still on the snapshot, so un-shuffle keeps them.
        assert_eq!(q.shuffle_orig.as_ref().unwrap().len(), 6);
    }

    // `on_track_failed` retries a track once and marks it. Without a reset that reads as "once,
    // ever": the same song, played again tomorrow, would get no retry at all.
    #[test]
    fn moving_the_pointer_clears_the_one_retry_marker() {
        let mut q = QueueState {
            items: vec![song("a", None), song("b", None)],
            current: 0,
            retried: Some("a".into()),
            starved: Some(("a".into(), MAX_STARVE_RELOADS)),
            ..QueueState::default()
        };
        q.seek_to(1);
        assert_eq!(q.retried, None);
        assert_eq!(q.starved, None, "the next play of a starved track gets fresh links again");
        // As does playing it again as a new queue (`play_song`, `play_tracks`).
        q.starved = Some(("b".into(), MAX_STARVE_RELOADS));
        q.keep_context(0.0);
        assert_eq!(q.starved, None);
    }

    // #956: a link slower than playback gets a fresh one, and one more, then playback is left to
    // stutter rather than asking YouTube from the user's IP for every dry spell.
    #[test]
    fn a_starving_track_gets_two_fresh_links_per_play() {
        let mut q = QueueState::default();
        assert_eq!(q.starve_reload("a"), Some(1));
        assert_eq!(q.starve_reload("a"), Some(2));
        assert_eq!(q.starve_reload("a"), None);
        assert_eq!(q.starve_reload("a"), None, "stays spent");
        // Another track starving is its own budget.
        assert_eq!(q.starve_reload("b"), Some(1));
    }

    // A cached URL has to outlive the track, not just the load. googlevideo keeps serving a
    // response it already started, so a stale URL plays from the top and dies on the first seek.
    #[test]
    fn a_cached_url_must_outlive_the_track_it_is_replayed_for() {
        let now = 1_000;
        let three_minutes = 180;
        let an_hour = 3_847; // the mix from issue #188

        // A row with ten minutes left: fine for a song, not for the mix.
        let ten_minutes_left = now + 600;
        assert!(ten_minutes_left > cache_horizon(now, three_minutes));
        assert!(ten_minutes_left < cache_horizon(now, an_hour));

        // Unknown length falls back to the old load-only margin rather than refusing everything.
        assert_eq!(cache_horizon(now, 0), now + 60);
    }

    // The one that silently breaks: a duplicate sitting *before* the playing track. Removing it
    // renumbers the queue, so `current` has to follow its own song or the insert lands one slot off.
    #[test]
    fn dropping_a_duplicate_before_the_current_track_moves_the_current_index() {
        let mut items =
            vec![song("dup", None), song("a", None), song("b", None), song("dup", None)];
        let mut current = 1; // playing "a"
        let ids = HashSet::from(["dup"]);
        assert!(drop_duplicates(&mut items, &mut current, &ids));

        let left: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(left, ["a", "b"]);
        assert_eq!(current, 0); // still playing "a"
        assert_eq!(guest_insert_index(&items, current), 1); // the add lands right after it

        // The playing track is exempt: "play next" on the current song is a repeat gesture.
        let mut items = vec![song("a", None), song("b", None)];
        let mut current = 0;
        assert!(!drop_duplicates(&mut items, &mut current, &HashSet::from(["a"])));
        assert_eq!(items.len(), 2);
    }

    // A link's Play now: the queue it was opened over stays whole behind it, shuffled or not.
    #[test]
    fn play_now_cuts_in_and_keeps_the_queue() {
        let queued = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let ids = |items: &[innertube::SongItem]| {
            items.iter().map(|i| i.video_id.clone()).collect::<Vec<_>>()
        };
        let mut q = QueueState {
            items: vec![song("a", None), song("c", None), queued("mine"), song("b", None)],
            current: 1,
            shuffle_orig: Some(vec![song("a", None), song("b", None), song("c", None)]),
            ..QueueState::default()
        };
        assert_eq!(q.cut_in(song("link", None), false), 2);
        assert_eq!(ids(&q.items), ["a", "c", "link", "mine", "b"]);
        assert_eq!(ids(q.shuffle_orig.as_ref().unwrap()), ["a", "b", "c", "link"]);
        // The song that is playing is not doubled.
        assert_eq!(q.cut_in(song("c", None), false), 1);
        assert_eq!(q.items.len(), 5);
        // A copy waiting in Play next moves; the list's own stays, unless duplicates are off.
        assert_eq!(q.cut_in(queued("mine"), false), 2);
        assert_eq!(ids(&q.items), ["a", "c", "mine", "link", "b"]);
        assert_eq!(q.cut_in(song("a", None), true), 1, "a played copy went, `current` followed");
        assert_eq!(ids(&q.items), ["c", "a", "mine", "link", "b"]);

        // Over a suggestion, which the snapshot does not hold: the playlist's rest stays ahead.
        let mut q = QueueState {
            items: vec![song("a", None), song("s", None), song("b", None)],
            current: 1,
            shuffle_orig: Some(vec![song("a", None), song("b", None)]),
            ..QueueState::default()
        };
        assert_eq!(q.cut_in(song("link", None), false), 2);
        assert_eq!(ids(q.shuffle_orig.as_ref().unwrap()), ["a", "link", "b"]);
    }

    // "Add to queue" lands at the tail (#369): behind the rest of the playing playlist and earlier
    // adds, ahead of autoplay's filler. A radio is filler from its first track, so there it goes
    // behind the manual adds right after the playing track.
    #[test]
    fn add_to_queue_goes_to_the_tail_ahead_of_autoplay() {
        let queued = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let added = |id: &str| innertube::SongItem { queued_end: true, ..song(id, None) };
        let auto = |id: &str| innertube::SongItem { autoplay: true, ..song(id, None) };

        // Plain playlist queue: after its last track.
        let q = QueueState {
            items: vec![song("a", None), song("b", None), song("c", None)],
            current: 0,
            ..QueueState::default()
        };
        assert_eq!(enqueue_at(&q), 3);

        // Past a waiting "Play next" and behind earlier adds, ahead of autoplay.
        let q = QueueState {
            items: vec![song("a", None), queued("mine"), song("b", None), added("x1"), auto("r1")],
            current: 0,
            ..QueueState::default()
        };
        assert_eq!(enqueue_at(&q), 4);

        // A radio: ahead of the generated tracks, behind what was added before.
        let q = QueueState {
            items: vec![song("r1", None), added("x1"), song("r2", None), song("r3", None)],
            current: 0,
            radio: true,
            ..QueueState::default()
        };
        assert_eq!(enqueue_at(&q), 2);

        // Nothing after the playing track: appended, not out of bounds.
        let q = QueueState { items: vec![song("a", None)], current: 0, ..QueueState::default() };
        assert_eq!(enqueue_at(&q), 1);
    }

    // The rest of a long playing playlist arrives page by page after playback starts. It has to go
    // in front of what the user added at the tail, or their adds end up in the middle of it.
    #[test]
    fn the_playing_playlists_next_page_goes_in_front_of_the_adds() {
        let queued = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let added = |id: &str| innertube::SongItem { queued_end: true, ..song(id, None) };
        let auto = |id: &str| innertube::SongItem { autoplay: true, ..song(id, None) };
        let ids = |q: &QueueState| q.items.iter().map(|i| i.video_id.clone()).collect::<Vec<_>>();

        let mut q = QueueState {
            items: vec![song("a1", None), queued("p"), song("a2", None), added("x1"), auto("r1")],
            current: 0,
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("a3", None), song("a4", None)], true, false);
        assert_eq!(ids(&q), ["a1", "p", "a2", "a3", "a4", "x1", "r1"]);

        // Nothing of the playlist left upcoming, only an add: the page still goes in front of it.
        let mut q = QueueState {
            items: vec![song("a1", None), added("x1")],
            current: 0,
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("a2", None)], true, false);
        assert_eq!(ids(&q), ["a1", "a2", "x1"]);
    }

    // Adding a song already waiting in the manual block moves that row: one copy, never two, and
    // the same answer with "Prevent duplicates" off. The playlist's own rows and what already
    // played are not the block, so queueing one of those is still a deliberate copy.
    #[test]
    fn a_second_add_of_a_queued_song_moves_it_instead_of_doubling() {
        let queued = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let added = |id: &str| innertube::SongItem { queued_end: true, ..song(id, None) };
        let ids = |items: &[innertube::SongItem]| {
            items.iter().map(|i| i.video_id.clone()).collect::<Vec<_>>()
        };
        let mut items = vec![
            song("played", None),
            song("a", None),
            queued("b"),
            song("b", None), // the playlist's own copy: a deliberate duplicate when added
            added("c"),
        ];
        let idset = HashSet::from(["b", "c"]);
        assert!(drop_manual_copies(&mut items, 1, &idset));
        // Both manual copies went; the playlist's own "b" stays where the playlist has it.
        assert_eq!(ids(&items), ["played", "a", "b"]);
        // The moved row lands where the add goes: right behind the playing track.
        assert_eq!(guest_insert_index(&items, 1), 2);
        // Only the playlist's copy left: nothing in the block to move, so a second pass is a no-op.
        assert!(!drop_manual_copies(&mut items, 1, &HashSet::from(["b"])));
        assert_eq!(ids(&items), ["played", "a", "b"]);
    }

    #[test]
    fn mixes_are_not_walked() {
        assert!(is_mix(Some("VLRDCLAK5uy_abc"))); // a mix as the playlist page sees it
        assert!(is_mix(Some("RDAMVMxyz")));
        assert!(!is_mix(Some("VLPL123")));
        assert!(!is_mix(Some("VLOLAK5uy_abc")));
        assert!(!is_mix(None));
    }

    /// A row removed while shuffled stays gone when shuffle goes off, and of two copies of a song
    /// only the one removed leaves the snapshot.
    #[test]
    fn removed_row_stays_out_after_unshuffle() {
        let row = |id: &str, set: &str| innertube::SongItem {
            set_video_id: Some(set.into()),
            ..song(id, None)
        };
        let orig = vec![row("a", "1"), row("b", "2"), row("c", "3"), row("b", "4")];
        let mut q = QueueState {
            items: vec![row("a", "1"), row("b", "4"), row("c", "3"), row("b", "2")],
            shuffle_orig: Some(orig),
            ..Default::default()
        };
        assert_eq!(q.remove_row(3).set_video_id.as_deref(), Some("2"));
        let orig = q.shuffle_orig.take().unwrap();
        let sets = orig.iter().map(|s| s.set_video_id.clone().unwrap()).collect::<Vec<_>>();
        assert_eq!(sets, ["1", "3", "4"]);
        let (items, _) = unshuffled(orig, &HashSet::from(["a".to_owned()]), "a", 0);
        assert_eq!(items.iter().filter(|s| s.video_id == "b").count(), 1);
        // A carried "Play next" of a song the playlist also holds has no snapshot row of its own.
        let mut q = QueueState {
            items: vec![row("a", "1"), song("c", Some("me")), row("c", "3")],
            shuffle_orig: Some(vec![row("a", "1"), row("c", "3")]),
            ..Default::default()
        };
        q.remove_row(1);
        assert_eq!(q.shuffle_orig.unwrap().len(), 2, "the playlist's own copy stays");
    }

    /// The queue panel's selection taken out in one go: the playing row stays, `current` and the
    /// primed index follow their songs, and the snapshot loses the same rows.
    #[test]
    fn removing_several_rows_keeps_the_pointer_and_the_primed_song() {
        let queue = |primed| QueueState {
            items: ["a", "b", "c", "d", "e", "f"].map(|id| song(id, None)).to_vec(),
            shuffle_orig: Some(["f", "e", "d", "c", "b", "a"].map(|id| song(id, None)).to_vec()),
            current: 2,
            lookahead_loaded: primed,
            ..Default::default()
        };
        let ids = |items: &[innertube::SongItem]| {
            items.iter().map(|i| i.video_id.as_str()).collect::<String>()
        };
        // One before the playing row, the playing row itself and one after the primed one.
        let mut q = queue(Some(3));
        assert_eq!(q.remove_rows(|i, _| [0, 2, 4].contains(&i)), Some(false));
        assert_eq!((ids(&q.items).as_str(), q.current, q.lookahead_loaded), ("bcdf", 1, Some(2)));
        assert_eq!(ids(q.shuffle_orig.as_ref().unwrap()), "fdcb");
        // The primed song goes: mpv has to drop it.
        let mut q = queue(Some(3));
        assert_eq!(q.remove_rows(|i, _| i >= 3), Some(true));
        assert_eq!((ids(&q.items).as_str(), q.current, q.lookahead_loaded), ("abc", 2, None));
        // Nothing primed is nothing to drop, and only the playing row picked is nothing gone.
        assert_eq!(queue(None).remove_rows(|i, _| i == 5), Some(false));
        let mut q = queue(Some(3));
        assert_eq!(q.remove_rows(|i, _| i == 2 || i == 9), None);
        assert_eq!((q.items.len(), q.lookahead_loaded), (6, Some(3)));
    }

    /// Ticked rows land together in front of the slot, in their order, whichever side of it they
    /// come from; the playing row and what played before it never move.
    #[test]
    fn moving_several_rows_brings_them_together_in_order() {
        let moved_at = |current, rows: &[usize], slot| {
            let mut q = QueueState {
                items: (b'a'..=b'h').map(|c| song(&(c as char).to_string(), None)).collect(),
                current,
                ..Default::default()
            };
            q.items[7].autoplay = true;
            let any = q.move_rows(&q.steps_to(rows.to_vec(), slot));
            let ids = q.items.iter().map(|i| i.video_id.as_str()).collect::<String>();
            (ids, any, q.items.iter().any(|i| i.autoplay))
        };
        let moved = |rows: &[usize], slot| moved_at(1, rows, slot);
        // From both sides of the slot, autoplay's own row adopted on the way.
        assert_eq!(moved(&[7, 4, 3], 6), ("abcfdehg".into(), true, false));
        assert_eq!(moved(&[5, 3, 6], 2), ("abdfgceh".into(), true, true));
        // Side by side already, and dropped on its own edge: the queue stays as it is.
        assert_eq!(moved(&[3, 4], 3), ("abcdefgh".into(), false, true));
        assert_eq!(moved(&[3], 4), ("abcdefgh".into(), false, true));
        // To the end, and rows that may not move left out.
        assert_eq!(moved(&[2, 3], 8), ("abefghcd".into(), true, true));
        assert_eq!(moved(&[0, 1], 5), ("abcdefgh".into(), false, true));
        // Play next, and the next song came on before it ran: right behind that one, still in order.
        assert_eq!(moved_at(2, &[4, 5], 2), ("abcefdgh".into(), true, true));
        assert_eq!(moved_at(2, &[3, 4], 2), ("abcdefgh".into(), false, true));
        assert_eq!(moved_at(2, &[2, 4], 2), ("abcedfgh".into(), true, true));
    }

    #[test]
    fn unshuffle_restores_order_and_current() {
        let orig = vec![song("a", None), song("b", None), song("c", None), song("d", None)];
        let heard = |ids: &[&str]| ids.iter().map(|s| (*s).to_owned()).collect::<HashSet<String>>();
        let ids = |items: &[innertube::SongItem]| {
            items.iter().map(|i| i.video_id.clone()).collect::<Vec<_>>()
        };
        // Shuffle played "c" first → nothing upcoming has been heard, plain restore.
        let (items, idx) = unshuffled(orig.clone(), &heard(&["c"]), "c", 9);
        assert_eq!(ids(&items), ["a", "b", "c", "d"]);
        assert_eq!(idx, 2);
        // A full shuffled pass ending on "c": "d" already played, so it must not come back as
        // up-next; "a"/"b" stay behind the playing track as hidden history.
        let (items, idx) = unshuffled(orig.clone(), &heard(&["a", "b", "c", "d"]), "c", 9);
        assert_eq!(ids(&items), ["a", "b", "c"]);
        assert_eq!(idx, 2);
        // Partial pass: only the heard ones are dropped from upcoming, order otherwise intact.
        let (items, idx) = unshuffled(orig.clone(), &heard(&["a", "c"]), "a", 9);
        assert_eq!(ids(&items), ["a", "b", "d"]);
        assert_eq!(idx, 0);
        // Playing id absent from the snapshot → fallback index, clamped to len-1.
        let (_, idx) = unshuffled(orig, &HashSet::new(), "zz", 9);
        assert_eq!(idx, 3);

        // "Play next" adds are appended to the snapshot as they're made, so a plain restore would
        // drop them behind the whole playlist. They belong right after the playing track.
        let with_adds = vec![
            song("a", None),
            song("b", None),
            song("c", None),
            innertube::SongItem { queued: true, ..song("mine1", None) },
            innertube::SongItem { queued: true, ..song("mine2", None) },
        ];
        let (items, idx) = unshuffled(with_adds, &heard(&["a"]), "a", 9);
        assert_eq!(ids(&items), ["a", "mine1", "mine2", "b", "c"]);
        assert_eq!(idx, 0);

        // "Add to queue" adds go behind the playlist instead (#369), Play next still in front.
        let with_adds = vec![
            song("a", None),
            song("b", None),
            innertube::SongItem { queued_end: true, ..song("tail", None) },
            song("c", None),
            innertube::SongItem { queued: true, ..song("mine", None) },
        ];
        let (items, _) = unshuffled(with_adds, &heard(&["a"]), "a", 9);
        assert_eq!(ids(&items), ["a", "mine", "b", "c", "tail"]);
    }

    #[test]
    fn shuffle_preserves_prefix_and_multiset() {
        let ids: Vec<String> = (0..10).map(|i| format!("t{i}")).collect();
        let mut items: Vec<_> = ids.iter().map(|id| song(id, None)).collect();
        shuffle_upcoming(&mut items, 2, false);
        // The playing track and the already-played prefix stay put…
        for (i, id) in ids.iter().take(3).enumerate() {
            assert_eq!(&items[i].video_id, id);
        }
        // …and the whole queue is a permutation (nothing lost, nothing duplicated).
        let mut got: Vec<_> = items.iter().map(|i| i.video_id.clone()).collect();
        got.sort();
        let mut want = ids.clone();
        want.sort();
        assert_eq!(got, want);
    }

    // Started partway into a playlist, shuffle turned on after: the songs before it have their turn
    // too, and only what was played stays behind.
    #[test]
    fn shuffle_turned_on_partway_takes_in_the_whole_playlist() {
        let added = |id: &str| innertube::SongItem { queued_end: true, ..song(id, None) };
        let mut items: Vec<_> = (0..8).map(|i| song(&format!("p{i}"), None)).collect();
        items.insert(1, added("mine"));
        let mut q = QueueState { items, current: 5, epoch: 3, ..QueueState::default() };
        assert_eq!(q.items[5].video_id, "p4");
        q.seek_to(6); // p4 was played, now p5
        assert!(q.set_shuffle(Shuffle::On, false));
        assert_eq!(joined(&q.items[..=q.current]), "mine,p4,p5", "played rows and an add stay");
        let mut next: Vec<_> = q.items[q.current + 1..].iter().map(|i| &*i.video_id).collect();
        next.sort();
        assert_eq!(next, ["p0", "p1", "p2", "p3", "p6", "p7"]);

        // Off puts the playlist back in its order, still on the playing song.
        assert!(q.set_shuffle(Shuffle::Off, false));
        assert_eq!(q.items[q.current].video_id, "p5");
        assert_eq!(joined(&q.items), "p0,mine,p1,p2,p3,p4,p5,p6,p7");

        // Gone to another queue and Back to this one: still played, under its other version too.
        q.keep_context(0.0);
        q.epoch += 1;
        let prev = q.prev_context.take().unwrap();
        q.restore_context(prev);
        let p4 = q.items.iter_mut().find(|i| i.video_id == "p4").unwrap();
        (p4.video_id, p4.counterpart) = ("p4-video".into(), Some("p4".into()));
        assert!(q.set_shuffle(Shuffle::On, false));
        assert_eq!(joined(&q.items[..=q.current]), "mine,p4-video,p5");
        assert!(q.set_shuffle(Shuffle::Off, false));

        // Another queue starts with a clean slate, and a radio has nothing to go back for.
        q.epoch += 1;
        assert!(q.set_shuffle(Shuffle::On, false));
        assert_eq!(joined(&q.items[..=q.current]), "mine,p5");
        let mut q =
            QueueState { items: playlist(4), current: 2, radio: true, ..QueueState::default() };
        assert!(q.set_shuffle(Shuffle::On, false));
        assert_eq!(joined(&q.items[..3]), "now,p0,p1");
    }

    #[test]
    fn new_queue_shuffle_plays_clicked_track_first() {
        let ids: Vec<String> = (0..10).map(|i| format!("t{i}")).collect();
        let mut items: Vec<_> = ids.iter().map(|id| song(id, None)).collect();
        let cur = shuffle_new_queue(&mut items, 7);
        assert_eq!(cur, 0);
        assert_eq!(items[0].video_id, "t7"); // the clicked track plays first…
        let mut got: Vec<_> = items.iter().map(|i| i.video_id.clone()).collect();
        got.sort();
        let mut want = ids.clone();
        want.sort();
        assert_eq!(got, want); // …and the rest is a permutation of everything else
                               // Degenerate cases: empty and single-item queues don't panic.
        let mut empty: Vec<innertube::SongItem> = vec![];
        assert_eq!(shuffle_new_queue(&mut empty, 3), 0);
        let mut one = vec![song("only", None)];
        assert_eq!(shuffle_new_queue(&mut one, 5), 0);
        assert_eq!(one[0].video_id, "only");
    }

    #[test]
    fn manual_adds_survive_context_switch() {
        let solo = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        // Playing B (index 1); Q1/Q2 are unplayed manual adds, Q0 already played — only the
        // unplayed ones carry into a new queue.
        let items = vec![solo("q0"), song("b", None), solo("q1"), song("c", None), solo("q2")];
        let carried = upcoming_queued(&items, 1);
        let ids: Vec<_> = carried.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, ["q1", "q2"]);
        // Nothing queued upcoming → nothing carried.
        assert!(upcoming_queued(&[song("a", None)], 0).is_empty());
    }

    #[test]
    fn shuffle_leaves_manual_queue_block_in_place() {
        let solo = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let mut items = vec![song("now", None), solo("q1"), solo("q2")];
        items.extend((0..8).map(|i| song(&format!("t{i}"), None)));
        shuffle_upcoming(&mut items, 0, false);
        // The manual "Next in queue" block still plays next, in order.
        assert_eq!(items[1].video_id, "q1");
        assert_eq!(items[2].video_id, "q2");
        // Everything is still a permutation (nothing lost).
        assert_eq!(items.len(), 11);
    }

    // A whole album queued with "Play next" is a set of tracks the user shuffles like any other:
    // the block keeps its place at the front, its own tracks get randomized. Songs queued one at a
    // time keep the order they were queued in.
    #[test]
    fn shuffle_randomizes_a_play_next_album_but_not_loose_adds() {
        let solo = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let from = |id: &str, name: &str| innertube::SongItem {
            queued: true,
            queued_from: Some(name.into()),
            ..song(id, None)
        };
        let mut moved = false;
        for _ in 0..20 {
            let mut items = vec![song("now", None), solo("q1"), solo("q2")];
            items.extend((0..12).map(|i| from(&format!("a{i}"), "Album")));
            items.extend((0..4).map(|i| song(&format!("t{i}"), None)));
            shuffle_upcoming(&mut items, 0, false);
            // The loose adds stay where they were, in order, ahead of the album block.
            assert_eq!(items[1].video_id, "q1");
            assert_eq!(items[2].video_id, "q2");
            // The album block stays a block — it just plays in a different order inside it.
            let block: Vec<_> = items[3..15].iter().map(|i| i.video_id.clone()).collect();
            assert!(block.iter().all(|id| id.starts_with('a')), "the block kept its place");
            moved |= block != (0..12).map(|i| format!("a{i}")).collect::<Vec<_>>();
            let mut sorted = block.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), 12, "nothing lost or duplicated");
        }
        assert!(moved, "the album block was never shuffled");
    }

    #[test]
    fn shuffle_keeps_autoplay_after_queue_tracks() {
        let auto = |id: &str| innertube::SongItem { autoplay: true, ..song(id, None) };
        // Playing index 0; upcoming = 4 playlist tracks + 4 autoplay tracks.
        let mut items = vec![song("now", None)];
        items.extend((0..4).map(|i| song(&format!("p{i}"), None)));
        items.extend((0..4).map(|i| auto(&format!("a{i}"))));
        shuffle_upcoming(&mut items, 0, false);
        // Every playlist track still comes before every autoplay track.
        let flags: Vec<bool> = items[1..].iter().map(|i| i.autoplay).collect();
        assert_eq!(flags, [false, false, false, false, true, true, true, true]);
        assert_eq!(items.len(), 9);
    }

    // An add at the tail plays after the playlist, shuffled or not, and keeps the order it was
    // added in (#369).
    #[test]
    fn shuffle_keeps_tail_adds_behind_the_playlist_in_their_order() {
        let added = |id: &str| innertube::SongItem { queued_end: true, ..song(id, None) };
        let auto = |id: &str| innertube::SongItem { autoplay: true, ..song(id, None) };
        let mut items = vec![song("now", None)];
        items.extend((0..6).map(|i| song(&format!("p{i}"), None)));
        items.extend((0..4).map(|i| added(&format!("x{i}"))));
        items.extend((0..2).map(|i| auto(&format!("a{i}"))));
        shuffle_upcoming(&mut items, 0, false);
        let ids: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        let mut playlist = ids[1..7].to_vec();
        playlist.sort_unstable();
        assert_eq!(playlist, ["p0", "p1", "p2", "p3", "p4", "p5"]);
        assert_eq!(ids[7..11], ["x0", "x1", "x2", "x3"]);
        assert!(items[11..].iter().all(|i| i.autoplay));
    }

    // "Shuffle the whole queue": adds are mixed in with the playlist. Play next still plays next
    // and autoplay still comes last.
    #[test]
    fn shuffling_the_whole_queue_mixes_the_adds_in() {
        let queued = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let added = |id: &str| innertube::SongItem { queued_end: true, ..song(id, None) };
        let auto = |id: &str| innertube::SongItem { autoplay: true, ..song(id, None) };
        let mut items = vec![song("now", None), queued("next")];
        items.extend((0..20).map(|i| song(&format!("p{i}"), None)));
        items.extend((0..20).map(|i| added(&format!("x{i}"))));
        items.extend((0..2).map(|i| auto(&format!("a{i}"))));
        let before: HashSet<String> = items.iter().map(|i| i.video_id.clone()).collect();
        shuffle_upcoming(&mut items, 0, true);
        assert_eq!(items[1].video_id, "next");
        assert!(items[42..].iter().all(|i| i.autoplay));
        assert_eq!(items.iter().map(|i| i.video_id.clone()).collect::<HashSet<_>>(), before);
        // The odds of all twenty adds still sitting behind the playlist are 1 in 40 choose 20.
        assert!(items[2..22].iter().any(|i| i.queued_end), "adds are mixed into the playlist");
    }

    fn sug(id: &str) -> innertube::SongItem {
        innertube::SongItem { suggested: true, ..song(id, None) }
    }

    fn joined(items: &[innertube::SongItem]) -> String {
        items.iter().map(|i| i.video_id.as_str()).collect::<Vec<_>>().join(",")
    }

    fn playlist(n: usize) -> Vec<innertube::SongItem> {
        std::iter::once(song("now", None))
            .chain((0..n).map(|i| song(&format!("p{i}"), None)))
            .collect()
    }

    // Dynamic shuffle: two of the playlist's tracks, then a suggestion, and the playing track is the
    // first of the two. What doesn't fit is dropped.
    #[test]
    fn suggestions_go_in_every_third_track() {
        let mut items = playlist(9);
        let fresh = (0..6).map(|i| song(&format!("s{i}"), None)).collect();
        assert_eq!(interleave_suggestions(&mut items, 0, fresh, false), 5);
        assert_eq!(joined(&items), "now,p0,s0,p1,p2,s1,p3,p4,s2,p5,p6,s3,p7,p8,s4");
        assert_eq!(items.iter().filter(|i| i.suggested).count(), 5, "each one is marked");
    }

    // Turned on mid-song with the next track already primed (the owner's report): the playing
    // track and the primed one are the two, the third song is a suggestion. It used to start
    // counting after the primed track, so four playlist songs played before the first suggestion.
    #[test]
    fn the_playing_and_primed_tracks_count_toward_the_first_suggestion() {
        let mut items = playlist(6);
        let fresh = (0..3).map(|i| song(&format!("s{i}"), None)).collect();
        interleave_suggestions(&mut items, 1, fresh, false);
        assert_eq!(joined(&items), "now,p0,s0,p1,p2,s1,p3,p4,s2,p5");
        // A played suggestion resets the count: the next one waits for two more of the playlist's.
        let mut items = vec![song("p0", None), sug("s0"), song("now", None)];
        items.extend((1..4).map(|i| song(&format!("p{i}"), None)));
        interleave_suggestions(&mut items, 2, vec![song("s1", None)], false);
        assert_eq!(joined(&items), "p0,s0,now,p1,s1,p2,p3");
    }

    // A top-up carries on where the last one left off: rows already in place never move, and
    // nothing lands in front of the primed track.
    #[test]
    fn a_top_up_carries_on_after_the_last_suggestion() {
        let mut items = playlist(7);
        items.insert(3, sug("s0"));
        let fresh = vec![song("s1", None), song("s2", None)];
        assert_eq!(interleave_suggestions(&mut items, 0, fresh, false), 2);
        assert_eq!(joined(&items), "now,p0,p1,s0,p2,p3,s1,p4,p5,s2,p6");

        let mut items = playlist(3);
        assert_eq!(interleave_suggestions(&mut items, 1, vec![song("s0", None)], false), 1);
        assert_eq!(joined(&items), "now,p0,s0,p1,p2", "right behind the primed p0, not before it");
    }

    // A suggestion only follows a playlist track: never inside Play next, never among the adds
    // behind the playlist (unless the whole queue is one mix), never into autoplay.
    #[test]
    fn suggestions_stay_among_the_playlists_own_tracks() {
        let queue = || {
            let mut items = playlist(3);
            items.insert(1, innertube::SongItem { queued: true, ..song("q", None) });
            for x in ["x0", "x1", "x2"] {
                items.push(innertube::SongItem { queued_end: true, ..song(x, None) });
            }
            items.push(innertube::SongItem { autoplay: true, ..song("a", None) });
            items
        };
        let fresh = || (0..3).map(|i| song(&format!("s{i}"), None)).collect();
        let mut items = queue();
        assert_eq!(interleave_suggestions(&mut items, 0, fresh(), false), 2);
        assert_eq!(joined(&items), "now,q,p0,s0,p1,p2,s1,x0,x1,x2,a");
        let mut items = queue();
        assert_eq!(interleave_suggestions(&mut items, 0, fresh(), true), 3);
        assert_eq!(joined(&items), "now,q,p0,s0,p1,p2,s1,x0,x1,s2,x2,a");
    }

    // A reshuffle (a playlist page arriving under shuffle) keeps them spread out, not clumped.
    #[test]
    fn a_reshuffle_keeps_suggestions_spread_out() {
        for _ in 0..20 {
            let mut items = playlist(20);
            let fresh = (0..6).map(|i| song(&format!("s{i}"), None)).collect();
            interleave_suggestions(&mut items, 0, fresh, false);
            shuffle_upcoming(&mut items, 0, false);
            assert_eq!(items.len(), 27);
            let at: Vec<usize> = (0..items.len()).filter(|&i| items[i].suggested).collect();
            assert_eq!(at, [2, 5, 8, 11, 14, 17]);
        }
    }

    // A suggestion off a page the walk hadn't reached yet: when the page arrives the song is a
    // playlist track, and it is queued once. A suggestion that's playing stays where it is.
    #[test]
    fn a_later_playlist_page_takes_over_its_own_suggestions() {
        let mut items = playlist(4);
        items.insert(3, sug("x"));
        items.insert(0, sug("y"));
        let mut q = QueueState {
            shuffle_orig: Some(items.iter().filter(|i| !i.suggested).cloned().collect()),
            items,
            current: 0,
            dynamic: true,
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("x", None), song("y", None), song("p9", None)], true, false);
        let count = |id: &str| q.items.iter().filter(|i| i.video_id == id).count();
        assert_eq!(count("x"), 1);
        assert!(q.items.iter().all(|i| !i.suggested), "both are playlist rows now");
        assert_eq!(q.items[0].video_id, "y", "the playing one stays where it is");
        assert_eq!(count("y"), 1, "and isn't queued again as the page's copy");
        assert_eq!(q.items.len(), 8);
        let orig = q.shuffle_orig.as_ref().unwrap();
        assert!(orig.iter().any(|i| i.video_id == "y"), "the snapshot keeps the playlist whole");

        // Heard before its page came: it isn't queued a second time either.
        let mut q = QueueState {
            items: vec![sug("h"), song("now", None), song("p0", None)],
            current: 1,
            shuffle_orig: Some(vec![song("now", None), song("p0", None)]),
            dynamic: true,
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("h", None), song("p1", None)], true, false);
        assert_eq!(q.items.iter().filter(|i| i.video_id == "h").count(), 1);
        assert!(!q.items[0].suggested);

        // The song a shuffle opened on, from a page still to come: that page does not bring it a
        // second time, and another copy of it later in the list still plays.
        let mut q = QueueState {
            items: vec![song("open", None), song("p0", None), song("p1", None)],
            shuffle_orig: Some(vec![song("p0", None), song("p1", None)]),
            opened_on: Some("open".into()),
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("p2", None), song("open", None)], true, false);
        assert_eq!(q.items[0].video_id, "open", "it plays on");
        assert_eq!(q.items.iter().filter(|i| i.video_id == "open").count(), 1);
        append_page(&mut q, vec![song("open", None), song("p3", None)], true, false);
        assert_eq!(q.items.iter().filter(|i| i.video_id == "open").count(), 2);
        assert_eq!(q.items.len(), 6);
        assert!(q.set_shuffle(Shuffle::Off, false));
        assert_eq!(q.items[q.current].video_id, "open", "and shuffle off stays on it");

        // Primed, then plain shuffle before it plays: it's the playlist's song now, so it stays.
        let mut q = QueueState {
            items: vec![song("now", None), sug("s"), song("p0", None)],
            lookahead_loaded: Some(1),
            shuffle_orig: Some(vec![song("now", None), song("p0", None)]),
            dynamic: true,
            ..QueueState::default()
        };
        append_page(&mut q, vec![song("s", None)], true, false);
        assert!(q.set_shuffle(Shuffle::On, false));
        assert_eq!(q.items.iter().filter(|i| i.video_id == "s").count(), 1);
    }

    // A count that comes due inside a Play next block waits for it: the suggestion goes after the
    // next playlist track, never between two rows the user lined up.
    #[test]
    fn suggestions_never_split_a_play_next_block() {
        let next = |id: &str| innertube::SongItem { queued: true, ..song(id, None) };
        let mut items = vec![song("a", None), song("now", None), next("n1"), next("n2")];
        items.extend((0..3).map(|i| song(&format!("p{i}"), None)));
        interleave_suggestions(&mut items, 2, vec![song("s0", None)], false);
        assert_eq!(joined(&items), "a,now,n1,n2,p0,s0,p1,p2");
    }

    // The track after the playing one is held for the lookahead even before it's primed: a prime
    // still resolving would otherwise land on a row a suggestion had pushed back.
    #[test]
    fn the_track_after_the_playing_one_is_never_displaced() {
        let q = QueueState { items: playlist(4), current: 0, ..QueueState::default() };
        assert_eq!(q.suggestion_pivot(), 1, "nothing primed yet: the next track is held anyway");
        let q = QueueState { lookahead_loaded: Some(1), ..q };
        assert_eq!(q.suggestion_pivot(), 1);
    }

    #[test]
    fn only_an_album_in_its_own_order_runs_on() {
        let song = |id: Option<&str>, name: &str| innertube::SongItem {
            album_id: id.map(Into::into),
            album: Some(name.into()),
            ..Default::default()
        };
        let mut q = QueueState {
            items: vec![
                song(Some("MPRE1"), "Hits"),
                song(Some("MPRE1"), "Hits"),
                song(Some("MPRE2"), "Hits"),
                song(None, "On disk"),
                song(None, "On disk"),
                innertube::SongItem::default(),
                innertube::SongItem::default(),
            ],
            ..QueueState::default()
        };
        let on = |q: &mut QueueState, at: usize| {
            q.current = at;
            q.runs_into(at + 1)
        };
        assert!(on(&mut q, 0));
        assert!(!on(&mut q, 1), "another album with the same name");
        assert!(!on(&mut q, 2));
        assert!(on(&mut q, 3), "a local album has no id");
        assert!(!on(&mut q, 5), "no album named");
        assert!(!on(&mut q, 6), "the end of the queue");
        q.current = 1;
        assert!(!q.runs_into(0), "round to the start again");
        q.current = 0;
        q.shuffle_orig = Some(vec![]);
        assert!(!q.runs_into(1), "shuffled");
    }

    // A crossfade flip forgets the primed next track with its karaoke marks, so the EOF that
    // follows no longer takes it as primed and loads it explicitly instead (#694).
    #[test]
    fn a_crossfade_flip_forgets_the_primed_track() {
        let mut q = QueueState {
            items: playlist(2),
            current: 0,
            lookahead_loaded: Some(1),
            lookahead_is_karaoke: true,
            lookahead_karaoke_model: Some(karaoke::models::ModelId::DEFAULT),
            ..QueueState::default()
        };
        assert!(q.forget_lookahead(), "one was primed");
        assert_eq!(q.lookahead_loaded, None);
        assert!(!q.lookahead_is_karaoke);
        assert_eq!(q.lookahead_karaoke_model, None);
        assert_ne!(
            q.lookahead_loaded,
            next_index(q.items.len(), q.current, q.repeat),
            "on_track_ended's primed check"
        );

        let mut q = QueueState { items: playlist(2), current: 0, ..QueueState::default() };
        assert!(!q.forget_lookahead(), "nothing primed");
    }

    // `start_current`'s load wipes whatever a prime appended behind the old track while the new
    // one resolved, so the marker and the karaoke next slots go with it and the follow-up prime
    // queues the next track again behind the new one.
    #[test]
    fn a_load_forgets_what_was_primed_behind_the_old_track() {
        let req = |id: &str| {
            let url = format!("https://example.invalid/{id}");
            karaoke_prepare_request(id, url.clone(), &url, &std::collections::HashMap::new(), 0)
        };
        let mut q = QueueState {
            items: playlist(3),
            current: 1,
            lookahead_loaded: Some(2),
            lookahead_is_karaoke: true,
            lookahead_karaoke_model: Some(karaoke::models::ModelId::DEFAULT),
            karaoke_cur: Some(req("now")),
            karaoke_next: Some(req("p1")),
            karaoke_next2: Some(req("p2")),
            ..QueueState::default()
        };
        q.loaded(req("p0"));
        assert_eq!(q.lookahead_loaded, None);
        assert!(!q.lookahead_is_karaoke);
        assert_eq!(q.lookahead_karaoke_model, None);
        assert!(q.karaoke_next.is_none());
        assert!(q.karaoke_next2.is_none());
        assert_eq!(q.karaoke_cur.as_ref().map(|r| r.video_id.as_str()), Some("p0"));
        assert_ne!(
            q.lookahead_loaded,
            next_index(q.items.len(), q.current, q.repeat),
            "on_track_ended's primed check"
        );
    }

    // `start_current` is marked in flight from its first line until it loads or gives up, and
    // only the generation it runs for counts as loading.
    #[test]
    fn a_load_in_flight_is_marked_until_it_ends() {
        let slot = AtomicU64::new(0);
        let pending = LoadInFlight::new(&slot, 1);
        assert_eq!(slot.load(Ordering::SeqCst), 1);
        assert!(loading_current(slot.load(Ordering::SeqCst), 1));
        assert!(!loading_current(slot.load(Ordering::SeqCst), 2), "superseded");
        drop(pending);
        assert_eq!(slot.load(Ordering::SeqCst), 0);
        assert!(!loading_current(0, 0), "nothing in flight before the first load");
    }

    // A superseded load ending (or starting late) must not clear or take back a newer one's mark.
    #[test]
    fn a_superseded_load_leaves_the_newer_mark() {
        let slot = AtomicU64::new(0);
        let first = LoadInFlight::new(&slot, 1);
        let second = LoadInFlight::new(&slot, 2);
        drop(first);
        assert_eq!(slot.load(Ordering::SeqCst), 2);
        let late = LoadInFlight::new(&slot, 1);
        assert_eq!(slot.load(Ordering::SeqCst), 2);
        drop(late);
        assert_eq!(slot.load(Ordering::SeqCst), 2);
        drop(second);
        assert_eq!(slot.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn dynamic_shuffle_asks_for_more_only_when_running_low() {
        let mut q = QueueState { items: playlist(12), ..QueueState::default() };
        assert_eq!(suggestion_anchor(&q, false), None, "not on");
        q.dynamic = true;
        assert_eq!(suggestion_anchor(&q, false).as_deref(), Some("now"), "none lined up yet");
        let fresh = (0..4).map(|i| song(&format!("s{i}"), None)).collect();
        interleave_suggestions(&mut q.items, 0, fresh, false);
        assert_eq!(suggestion_anchor(&q, false), None, "four ahead is enough");
        q.current = 3; // p1, past s0: three left, and room behind the last for more
        assert_eq!(suggestion_anchor(&q, false).as_deref(), Some("p1"));
        // Only one playlist track behind the last suggestion: nothing to put another after.
        let mut q = QueueState { items: playlist(3), dynamic: true, ..QueueState::default() };
        q.items.insert(3, sug("s0"));
        assert_eq!(joined(&q.items), "now,p0,p1,s0,p2");
        assert_eq!(suggestion_anchor(&q, false), None);
    }

    // The cycle: off, shuffle, dynamic, off. Off takes every suggestion with it but keeps the one
    // playing, where it is.
    #[test]
    fn dynamic_off_drops_the_suggestions_but_not_the_playing_one() {
        let orig: Vec<_> = (0..4).map(|i| song(&format!("p{i}"), None)).collect();
        let mut q = QueueState {
            items: vec![
                song("p1", None),
                sug("s0"),
                song("p3", None),
                sug("s1"),
                song("p0", None),
                song("p2", None),
            ],
            current: 1,
            shuffle_orig: Some(orig),
            dynamic: true,
            ..QueueState::default()
        };
        assert_eq!(q.shuffle_mode(), Shuffle::Dynamic);
        assert!(q.set_shuffle(Shuffle::Off, false));
        assert_eq!(q.shuffle_mode(), Shuffle::Off);
        // In behind p1, the playlist track that played before it, and the playlist carries on.
        assert_eq!(joined(&q.items), "p0,p1,s0,p2,p3");
        assert_eq!(q.items[q.current].video_id, "s0", "mpv's track is still the current row");
    }

    #[test]
    fn dynamic_back_to_shuffle_drops_only_upcoming_suggestions() {
        let mut q = QueueState {
            items: vec![
                sug("s0"),
                song("now", None),
                song("p0", None),
                sug("s1"),
                song("p1", None),
            ],
            current: 1,
            shuffle_orig: Some(vec![]),
            dynamic: true,
            ..QueueState::default()
        };
        assert!(q.set_shuffle(Shuffle::On, false));
        assert_eq!(joined(&q.items), "s0,now,p0,p1");
        assert!(!q.dynamic);
        assert!(!q.set_shuffle(Shuffle::On, false), "already there");
    }

    // Device link: the queue this desktop sends as the player carries dynamic shuffle and its
    // marks, and another device's queue shows them back in the panel's shape.
    #[test]
    fn device_link_carries_dynamic_shuffle() {
        let q = QueueState {
            items: vec![song("now", None), song("p0", None), sug("s0")],
            shuffle_orig: Some(vec![]),
            dynamic: true,
            ..QueueState::default()
        };
        let status = link_status(&q, true);
        assert!(status.shuffle && status.dynamic);
        assert_eq!(
            status.items.iter().map(|i| i.suggested).collect::<Vec<_>>(),
            [false, false, true]
        );

        let track = status.items[0].track.clone();
        let view = |status| crate::devicelink::RemoteView {
            track: track.clone(),
            playing: true,
            position_ms: 0,
            status,
            upcoming: vec![],
        };
        let shown = remote_queue_json(&view(Some(status.clone())));
        assert_eq!(shown["dynamic"], true);
        assert_eq!(shown["items"][2]["suggested"], true);
        assert_eq!(shown["items"][1]["suggested"], false);
        // A player from before dynamic shuffle, or no rows from it yet: plain.
        let old = listen_protocol::LinkStatus { dynamic: false, ..status.clone() };
        assert_eq!(remote_queue_json(&view(Some(old)))["dynamic"], false);
        assert_eq!(remote_queue_json(&view(None))["dynamic"], false);
    }

    // Playlists and albums only: a radio, a mix, or a playlist with no YouTube radio behind it
    // keeps the two-state button.
    #[test]
    fn dynamic_needs_a_playlist_radio() {
        let q = |source: &str| QueueState {
            source_id: Some(source.into()),
            radio_seed: radio_seed_for(Some(source.into())),
            ..QueueState::default()
        };
        assert!(q("VLPL123").dynamic_allowed());
        assert!(q("OLAK5uy_x").dynamic_allowed());
        assert!(!q("VLRDCLAK5uy_x").dynamic_allowed(), "a mix");
        assert!(!q(&format!("{LOCAL_PLAYLIST_PREFIX}7")).dynamic_allowed(), "no radio");
        assert!(!QueueState { radio: true, ..q("VLPL123") }.dynamic_allowed(), "a radio");
        assert!(!QueueState::default().dynamic_allowed(), "one song");
    }

    #[test]
    fn radio_seed_from_source() {
        // Playlist browseIds are VL-prefixed — stripped before building the radio id.
        // A mix is already a radio playlist — it seeds autoplay as itself, not wrapped again.
        assert_eq!(radio_seed_for(Some("VLRDCLAK5uy_x".into())).as_deref(), Some("RDCLAK5uy_x"));
        assert_eq!(radio_seed_for(Some("VLPL123".into())).as_deref(), Some("RDAMPLPL123"));
        // Album audio playlist ids come bare.
        assert_eq!(radio_seed_for(Some("OLAK5uy_x".into())).as_deref(), Some("RDAMPLOLAK5uy_x"));
        // No source (single song / artist top-songs) → no pinned seed.
        assert_eq!(radio_seed_for(None), None);
        // A playlist on this machine has no YouTube radio: autoplay seeds off the last track.
        assert_eq!(radio_seed_for(Some(format!("{LOCAL_PLAYLIST_PREFIX}7"))), None);
    }

    #[test]
    fn autoplay_merge_dedupes_and_caps() {
        let mut items = vec![song("a", None), song("b", None)];
        let existing: std::collections::HashSet<String> =
            items.iter().map(|i| i.video_id.clone()).collect();
        // "a" is already queued, "c" appears twice in the radio result — one copy survives.
        let fresh = vec![
            song("a", None),
            song("c", None),
            song("c", None),
            song("d", None),
            song("e", None),
        ];
        let added = merge_radio(&mut items, fresh, existing.clone(), 2);
        assert_eq!(added, 2); // cap honored: c + d, e cut off
        let ids: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d"]);
        // Appended tracks are marked autoplay (the UI's divider/badge key); originals aren't.
        assert!(items[2].autoplay && items[3].autoplay);
        assert!(!items[0].autoplay && !items[1].autoplay);
        // Nothing new in the radio result → 0, queue untouched (playback then stops as before).
        assert_eq!(merge_radio(&mut items.clone(), vec![song("a", None)], existing, 20), 0);
    }

    #[test]
    fn radio_puts_unheard_songs_first() {
        let mut items: Vec<_> = ["a", "b", "c", "d", "e"].map(|id| song(id, None)).into();
        let heard = [("a".to_owned(), 300), ("c".to_owned(), 100)].into();
        freshen(&mut items, &heard);
        let ids: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        // Unheard keep YouTube's order; heard follow, the one heard longest ago first.
        assert_eq!(ids, ["b", "d", "e", "c", "a"]);
    }

    #[test]
    fn loudness_gain_moves_toward_the_target() {
        // "As It Was" is at -6.23 LUFS, 0.77 dB over what YouTube Music plays at.
        assert_eq!(loudness_gain(Some(0.77)), Some(-0.77));
        assert_eq!(loudness_gain(Some(5.0)), Some(-5.0));
        // Exactly on target gets no filter at all.
        assert_eq!(loudness_gain(Some(0.0)), None);
        // Quieter masters are lifted: "Shape of You" is 0.65 dB under.
        assert_eq!(loudness_gain(Some(-0.65)), Some(0.65));
        // ...but by no more than the cap.
        assert_eq!(loudness_gain(Some(-8.0)), Some(MAX_BOOST_DB));
        // Extreme loudness clamps at −24 dB.
        assert_eq!(loudness_gain(Some(40.0)), Some(-24.0));
        // No metadata → no filter.
        assert_eq!(loudness_gain(None), None);
    }

    /// Clicking a song outside the queue replaces it, and Previous then has to reach the track
    /// that was playing, where it was left, with its own order and shuffle behind it.
    #[test]
    fn a_replaced_queue_comes_back_where_it_was_left() {
        let mut q = QueueState {
            items: vec![song("a", None), song("b", None), song("c", None)],
            current: 1,
            shuffle_orig: Some(vec![song("c", None), song("b", None), song("a", None)]),
            source_name: Some("Deep cuts".into()),
            source_id: Some("PL1".into()),
            radio_seed: Some("RDAMPLPL1".into()),
            ..QueueState::default()
        };

        q.keep_context(42.5);
        q.items = vec![song("clicked", None)]; // what `play_song` does next
        q.current = 0;
        assert!(q.shuffle_orig.is_none(), "the new queue starts on its own terms");

        let prev = q.prev_context.take().expect("the replaced queue is kept");
        assert_eq!(q.restore_context(prev), ("b".into(), 42.5));
        assert_eq!(
            q.items.iter().map(|i| i.video_id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(q.current, 1);
        assert_eq!(q.source_id.as_deref(), Some("PL1"));
        assert_eq!(q.radio_seed.as_deref(), Some("RDAMPLPL1"));
        assert!(q.shuffle_orig.is_some(), "shuffle came back with it");
        assert!(q.prev_context.is_none(), "one level deep: the restore is the end of it");
    }

    /// The panel's "Back to …" line is drawn from this, so it has to name the track Previous would
    /// actually start, and it has to disappear once the restore is out of reach.
    #[test]
    fn the_back_line_lasts_as_long_as_the_restore_does() {
        let mut q = QueueState {
            items: vec![song("a", None), song("b", None)],
            current: 1,
            ..QueueState::default()
        };
        assert_eq!(prev_track_title(&q), None, "nothing was replaced");

        q.keep_context(12.0);
        q.items = vec![song("clicked", None)];
        q.current = 0;
        assert_eq!(prev_track_title(&q), Some("b"));

        // The radio hydrated behind the clicked song and it played on: Previous has a track of its
        // own to reach now, so the kept queue and the line go.
        q.items.push(song("radio", None));
        q.seek_to(1);
        assert_eq!(prev_track_title(&q), None);
        // And back at the head (repeat-all wrapped, or the first row was clicked) it stays gone.
        q.seek_to(0);
        assert_eq!(prev_track_title(&q), None);
    }

    /// An empty queue is not a context worth coming back to — Previous would land on nothing.
    #[test]
    fn nothing_is_kept_from_an_empty_queue() {
        let mut q = QueueState::default();
        q.keep_context(0.0);
        assert!(q.prev_context.is_none());
    }

    /// Two resolves of one id share a turn, so the second waits for the first and then reads its
    /// cached URL. A different id never waits, and a finished id leaves the map.
    #[test]
    fn resolves_of_one_id_take_turns() {
        let busy = Default::default();
        let a = super::resolve_turn(&busy, "a");
        let again = super::resolve_turn(&busy, "a");
        assert!(std::sync::Arc::ptr_eq(&a, &again));
        {
            let _held = a.try_lock().unwrap();
            assert!(again.try_lock().is_err(), "the second resolve of `a` must wait its turn");
            assert!(super::resolve_turn(&busy, "b").try_lock().is_ok());
        }
        drop((a, again));
        let _c = super::resolve_turn(&busy, "c");
        assert_eq!(busy.lock().unwrap().len(), 1, "finished ids are pruned");
    }

    /// Pausing a Listen Together guest from a linked device or OS media key must never pause local
    /// mpv directly: with guest control off it is refused, and with guest control on it routes to
    /// the host so guest and host stay in sync (#988).
    #[test]
    fn guest_transport_never_pauses_locally() {
        use TransportDecision::*;
        use TransportIntent::*;
        let cases = [
            // Guest control OFF: Pause/Play/Toggle are blocked, never LocalPause/LocalPlay.
            (Pause, true, true, false, GuestBlocked),
            (Play, false, true, false, GuestBlocked),
            (Toggle, true, true, false, GuestBlocked),
            (Toggle, false, true, false, GuestBlocked),
            // Guest control ON: Pause/Play/Toggle route to the host instead of touching local mpv.
            (Pause, true, true, true, GuestRemote { play: false }),
            (Play, false, true, true, GuestRemote { play: true }),
            (Toggle, true, true, true, GuestRemote { play: false }),
            (Toggle, false, true, true, GuestRemote { play: true }),
            // Idempotent when guest is already in the requested state.
            (Pause, false, true, true, Noop),
            (Play, true, true, true, Noop),
            (Pause, false, true, false, Noop),
            (Play, true, true, false, Noop),
            // Standalone / host acts locally; Play is idempotent while already playing.
            (Pause, true, false, false, LocalPause),
            (Pause, false, false, false, LocalPause),
            (Play, false, false, false, LocalPlay),
            (Play, true, false, false, Noop),
            (Toggle, true, false, false, LocalToggle),
        ];
        for (intent, playing, guest, guest_control, expected) in cases {
            assert_eq!(
                decide_transport(intent, playing, guest, guest_control),
                expected,
                "{intent:?} playing={playing} guest={guest} guest_control={guest_control}"
            );
        }
    }
}
