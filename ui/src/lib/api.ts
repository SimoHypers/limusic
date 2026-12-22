// The UI's only door to Rust. context/11 UI contract — commands in, events out. The UI never
// touches YouTube; everything here is a Tauri command or event payload.
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { t } from './i18n.svelte';
import type { SearchState } from './personal';

/** How the signed-in user rated a track (innertube `Rating`). The three states are mutually
 *  exclusive: liking a disliked track clears the dislike, and vice versa. */
export type Rating = 'like' | 'dislike' | 'indifferent';

/** One run of an artist line: its text, plus a channel id when that run links an artist. */
export interface ArtistRun {
	text: string;
	id?: string;
}

export interface SongItem {
	video_id: string;
	title: string;
	artists: string;
	/** Primary artist's channel browseId (`UC…`), when linked — makes the artist name navigable. */
	artist_id?: string;
	/** The artist line run by run — a collab links each name to its own page. Empty/absent when
	 * nothing is linked; render plain `artists` then. */
	artist_runs?: ArtistRun[];
	album?: string;
	/** The album's browseId (`MPRE…`), when linked — makes the album navigable. */
	album_id?: string;
	/** Release year ("2025"), off the queue byline or the album page header (#664). */
	year?: string;
	duration?: string;
	/** Play count as YouTube abbreviates it ("53M"). Album, artist and search rows. */
	play_count?: string;
	thumbnail?: string;
	/** Item id within a playlist — present only on playlist tracks; needed to remove them. */
	set_video_id?: string;
	/** Collaborative playlists only: who added this track, and one avatar per person (several on a
	 * Taste Match row more than one member shares). */
	added_by?: string;
	added_by_avatars?: string[];
	/** When the track went into the playlist (unix seconds). Playlists on this machine only:
	 *  YouTube sends no such date for its own. */
	added_at?: number;
	/** The signed-in user's rating (absent when the response didn't say — same as 'indifferent'). */
	rating?: Rating;
	/** "Add to library" off the row's own menu, with a token for each direction. Absent on rows
	 *  YouTube sent no menu for, and on the ones built here (local files, On Repeat, a Listen
	 *  Together guest's queue) — the menu hides the action rather than offering a dead one.
	 *  Library ▸ Songs is not Liked Music: this is a feedback write, not a rating. */
	library?: { in_library: boolean; add_token?: string; remove_token?: string };
	/** Listen Together: name of the guest who added this queue item (session adds only). */
	queued_by?: string;
	/** Queued to play next ("Play next", or a guest's session add) — the "Next in queue" block. */
	queued?: boolean;
	/** Appended by "Add to queue" — its own block at the tail of the queue. */
	queued_end?: boolean;
	/** The album/playlist either block was added from, for its heading in the queue panel. */
	queued_from?: string;
	/** Appended by autoplay radio continuation — drives the queue's "Autoplay" divider + badge. */
	autoplay?: boolean;
	/** Lined up by dynamic shuffle between the playlist's tracks. Drives the row's sparkle. */
	suggested?: boolean;
	/** YouTube flags the track explicit. Browse/search rows only: `/next` carries no badge, so a
	 *  radio- or autoplay-appended track arrives without it. */
	explicit?: boolean;
	/** This row links a music video rather than the audio track. */
	is_video?: boolean;
	/** The same song's other version (its music video, or back to the audio track), when YouTube
	 *  paired them. What the player view's Song/Video switch plays (#442). */
	counterpart?: string;
	/** One of the user's own YouTube Music uploads. Set by Rust and passed straight back on play:
	 *  only an authenticated client can stream one, and the row is where that is known. */
	is_upload?: boolean;
}

export interface NowPlaying {
	videoId: string;
	title: string;
	artists: string;
	artistId?: string;
	/** The artist line run by run — links each artist of a collab separately. */
	artistRuns?: ArtistRun[];
	thumbnail?: string;
	duration?: string;
	album?: string | null;
	streamClient: string;
	/** The user's rating of the track (null if unknown). */
	rating?: Rating | null;
	/** YouTube's `musicVideoType` says this is a video upload, not the generated audio track.
	 *  Gates the player view's music-video mode. */
	isVideo?: boolean;
	/** A podcast episode: the transport offers speed and 15-second skips (#500). */
	isEpisode?: boolean;
	/** A broadcast on air: no length and nothing to seek, so a Live badge stands in for the bar (#424). */
	live?: boolean;
}

export type RepeatMode = 'off' | 'all' | 'one';

export interface QueueState {
	items: SongItem[];
	currentIndex: number;
	shuffle?: boolean;
	/** Dynamic shuffle: shuffle with suggestions lined up between the playlist's tracks. */
	dynamic?: boolean;
	repeat?: RepeatMode;
	/** What seeded the queue (playlist/album title, "<song> Radio") — the "Next from" header. */
	sourceName?: string | null;
	/** The playlist the queue was started from, when it was one. What "Remove from this playlist"
	 *  in the player's track menu writes to; absent for radios, single songs and guest queues. */
	sourceId?: string | null;
	/** Title of the track a click replaced this queue mid-play, for the panel's "Back to …" line.
	 *  Set only while `backToPrevious` would actually do something: at the head of the queue, with
	 *  a kept one behind it. */
	prevTrack?: string | null;
	/** The playing device's Autoplay setting: this desktop's, or a linked phone's while the bar
	 *  controls it. Absent from a phone that predates it. */
	autoplay?: boolean | null;
}

export interface Account {
	signedIn: boolean;
	name?: string | null;
	handle?: string | null;
	email?: string | null;
	thumbnail?: string | null;
	channelId?: string | null;
	canSwitch?: boolean;
	/** The cookie authenticated, but a multi-channel login is not complete until one is chosen. */
	selectionRequired?: boolean;
}

export interface AccountIdentity {
	/** Opaque, process-local selector. Raw delegated/data-sync ids stay in Rust. */
	selectionKey: string;
	name: string;
	handle?: string | null;
	email?: string | null;
	thumbnail?: string | null;
	channelId?: string | null;
	selected: boolean;
}

/** One saved Google account (multi-account). Display fields only — cookies stay in Rust. */
export interface SavedAccount {
	/** Opaque, process-local selector. */
	id: string;
	name?: string | null;
	handle?: string | null;
	email?: string | null;
	thumbnail?: string | null;
	/** The account whose session is currently driving requests. */
	active: boolean;
}

export interface BrowseItem {
	kind: 'song' | 'playlist' | 'album' | 'artist';
	/** videoId (song) or browseId (playlist/album/artist). */
	id: string;
	title: string;
	subtitle?: string;
	thumbnail?: string;
	/** "3:47" — song items from a list-style shelf only (card shelves don't carry one). */
	duration?: string;
	/** Song cards only: the track's album (`MPRE…`), what puts "Go to album" in its menus. */
	albumId?: string;
	/** Song cards only: the artist line run by run, so a card that gets played keeps its links. */
	artistRuns?: ArtistRun[];
	/** Play count as YouTube abbreviates it ("2.5B") — search song rows only. */
	playCount?: string;
	/** YouTube flags this track/album explicit. */
	explicit?: boolean;
	/** Song cards only: one of the user's own uploads. Carried into the SongItem `asSong` builds,
	 *  because that flag is what picks the login-only client chain when it plays. */
	isUpload?: boolean;
	/** A broadcast on air (home's Live section): the card wears a Live badge. UI-only. */
	live?: boolean;
}

export interface HomeSection {
	title: string;
	/** Which of home's known sections this is (`HOME_KINDS`), in any language. Absent otherwise. */
	kind?: string;
	items: BrowseItem[];
	moreBrowseId?: string;
	moreParams?: string;
}
/** A mood/genre filter chip above the home feed; `params` re-fetches home filtered to it. */
export interface HomeChip {
	title: string;
	params: string;
}
export interface HomePage {
	chips: HomeChip[];
	sections: HomeSection[];
	continuation?: string;
}

/**
 * The On Repeat auto-playlist's synthetic browseId (mirrors `ON_REPEAT_ID` in state.rs). It routes
 * like any other playlist; the only thing the UI does differently is draw an icon cover, because
 * a playlist built from local play counts has no artwork of its own.
 */
export const ON_REPEAT_ID = 'LIMUSIC_ON_REPEAT';

/**
 * Liked Music's browseId. YouTube edits this one through the rating endpoint, not `edit_playlist`,
 * so it is never an add/remove/rename target: liking the song is the edit.
 */
export const LIKED_MUSIC_ID = 'VLLM';

/**
 * YouTube Music's own Library ▸ Songs, despite the name: the songs saved to the account's library.
 * It browses like a playlist (no header, no sort menu), so `getPlaylist` reads it and the Library
 * page's Songs tab pages through it with `getPlaylistMore`.
 */
export const LIBRARY_SONGS_ID = 'FEmusic_liked_videos';

/**
 * The tracks the signed-in user uploaded to YouTube Music themselves. Browses like the songs grid
 * above, so the same tab component reads it; the rows come back with `is_upload` set, which is what
 * sends them down the login-only fallback chain when they play (issue #71).
 */
export const LIBRARY_UPLOADS_ID = 'FEmusic_library_privately_owned_tracks';

/**
 * Local music (Rust `local.rs`). A file on disk is a song whose `video_id` is `LOCAL:<path>`, and
 * an album of them is a browseId `LOCALALBUM:<key>` — so local items ride every existing surface
 * (cards, queue, Shortcuts, the album page) and play with no network.
 */
export const LOCAL_SONG_PREFIX = 'LOCAL:';
export const LOCAL_ALBUM_PREFIX = 'LOCALALBUM:';
/** An artist on this disk. Renders through the album route: same page, no YouTube channel. */
export const LOCAL_ARTIST_PREFIX = 'LOCALARTIST:';
/**
 * A playlist kept on this machine, no account needed (#251; mirrors `LOCAL_PLAYLIST_PREFIX` in
 * state.rs). The playlist commands answer it from SQLite, so it rides the same route and the same
 * calls as a YouTube playlist, and can hold local files as well as YouTube tracks.
 */
export const LOCAL_PLAYLIST_PREFIX = 'LOCALPLAYLIST:';
export const isLocalPlaylist = (id: string | undefined | null): boolean =>
	!!id && id.startsWith(LOCAL_PLAYLIST_PREFIX);
/** A YouTube mix (`RD…`, browsed as `VLRD…`): generated already, so dynamic shuffle has nothing to
 *  add to it (mirrors `is_mix` in state.rs). */
export const isMixId = (id: string | undefined | null): boolean =>
	!!id && id.replace(/^VL/, '').startsWith('RD');
/** Anything with no YouTube item behind it: nothing to share, no radio, no account to save it to. */
export const isLocalId = (id: string | undefined | null): boolean =>
	!!id &&
	(id.startsWith(LOCAL_SONG_PREFIX) ||
		id.startsWith(LOCAL_ALBUM_PREFIX) ||
		id.startsWith(LOCAL_ARTIST_PREFIX) ||
		id.startsWith(LOCAL_PLAYLIST_PREFIX));

export interface LocalLibrary {
	/** Watched folders, as absolute paths. */
	folders: string[];
	albums: BrowseItem[];
	artists: BrowseItem[];
	songs: SongItem[];
	/** Song/album/artist ids that were in the library but are gone from disk since the last scan. */
	removed: string[];
}

/** The orders YouTube itself can put a playlist in — everything in `SortKey` but our own `plays`. */
export type ServerSort = 'default' | 'newest' | 'oldest' | 'title' | 'artist' | 'album' | 'top';

export interface SortMenu {
	/** The order YouTube has this list in right now, when it is one we have a name for. */
	selected?: ServerSort;
	/**
	 * The choice is a write, so storing it makes YouTube Music and every other client follow.
	 * Playlists you own only: elsewhere the menu is view-only (Liked Music remembers the last order
	 * asked for anyway, someone else's playlist does not).
	 */
	editable: boolean;
}

/** One day bucket of the play history: YouTube's own heading plus that day's rows. */
export interface HistoryGroup {
	title: string;
	items: SongItem[];
}

export interface PlaylistPage {
	title?: string;
	subtitle?: string;
	thumbnail?: string;
	/** The playlist's own blurb, which the edit dialog prefills its description with. */
	description?: string;
	/** `PUBLIC` / `PRIVATE` / `UNLISTED`. Only playlists you own report it. */
	privacy?: string;
	/** Custom artwork picked on this machine; falls back to `thumbnail` when unset. */
	cover?: string;
	items: SongItem[];
	continuation?: string;
	/** True only when the signed-in user owns this playlist (rename/delete allowed). */
	owned: boolean;
	/** Collaboration is on: others can add to it, and each person may remove only what they added. */
	collaborative: boolean;
	/** A collaborative playlist the user was invited to, so may add to (not one only saved). */
	contributor: boolean;
	/** Absent on lists YouTube will not reorder: albums, its own radio mixes, On Repeat. */
	sortMenu?: SortMenu;
	/** YouTube's own suggestions shelf (`getPlaylistSuggestions`), on playlists you own under 100
	 *  tracks. The rest get suggestions all the same, from the playlist's radio. */
	suggestions?: string;
}
export interface PlaylistContinuation {
	items: SongItem[];
	continuation?: string;
}
/** One batch of suggestions; `refresh` swaps it for a fresh one. */
export interface PlaylistSuggestions {
	items: SongItem[];
	refresh?: string;
}

export interface ArtistCarousel {
	title: string;
	items: BrowseItem[];
	moreBrowseId?: string;
	moreParams?: string;
}
export interface SearchResults {
	top: BrowseItem[];
	songs: BrowseItem[];
	albums: BrowseItem[];
	artists: BrowseItem[];
	playlists: BrowseItem[];
}

/** Typeahead under a search field: query completions, then a few matching rows. */
export interface SearchSuggestions {
	queries: { text: string; /** One of the account's own past searches. */ history: boolean }[];
	items: BrowseItem[];
}

export interface AlbumPage {
	title?: string;
	artist?: string;
	artistId?: string;
	/** The artist line run by run — links each artist of a collaborative album separately. */
	artistRuns?: ArtistRun[];
	artistThumbnail?: string;
	subtitle?: string;
	secondSubtitle?: string;
	description?: string;
	thumbnail?: string;
	items: SongItem[];
	continuation?: string;
	/** The album itself is flagged explicit (the header wears the badge, not just some tracks). */
	explicit?: boolean;
	/** The album's audio playlist id (`OLAK5uy_…`) — autoplay's radio seed, and the save target. */
	playlistId?: string;
	/** Already saved to the signed-in user's library. */
	inLibrary: boolean;
	/** Card shelves under the tracks: other versions, more from the artist, related releases. */
	sections?: ArtistCarousel[];
	/** The album asked for is gone from YouTube and this is its re-release, under this id (#797). */
	movedTo?: string;
}

export interface ArtistPage {
	name?: string;
	/** Wide hero/banner image from the page header. */
	thumbnail?: string;
	/** Round channel avatar. Only channels YouTube Music doesn't treat as artists have one. */
	avatar?: string;
	description?: string;
	subscribers?: string;
	monthlyListeners?: string;
	channelId: string;
	subscribed: boolean;
	topSongs: SongItem[];
	/** `VL…` playlist of all the artist's top songs, behind the shelf's "See all". */
	topSongsId?: string;
	sections: ArtistCarousel[];
}

// --- commands (context/11) -----------------------------------------------------------------
// `recordHistory` is true only for a query the user submitted: a signed-in search is written to the
// account's YouTube search history, so a typeahead preview must stay anonymous (#203).
export const search = (query: string, recordHistory = false) =>
	invoke<SongItem[]>('search', { query, recordHistory });
/** Video uploads only: covers, live sets and remixes with no official release. Empty when the
 *  "hide music videos" setting is on. */
export const searchVideos = (query: string) => invoke<SongItem[]>('search_videos', { query });
/** One song or video by id, title and art included (a pasted YouTube link). */
export const song = (videoId: string) => invoke<SongItem>('song', { videoId });
/** Unfiltered search → categorized sections. */
export const searchAll = (query: string, recordHistory = false) =>
	invoke<SearchResults>('search_all', { query, recordHistory });
/** The typeahead. Signed in, yet never written to search history: it's the request YTM's own
 *  search box sends on every keystroke. */
export const searchSuggestions = (query: string) =>
	invoke<SearchSuggestions>('search_suggestions', { query });
/** Filtered "Show more" card search for one category (albums / artists / playlists). */
export const searchCards = (query: string, category: 'albums' | 'artists' | 'playlists') =>
	invoke<BrowseItem[]>('search_cards', { query, category });
export const play = (item: SongItem) => invoke<void>('play', { item });
/** `start` (seconds) opens the track that far in, for a timecode link. */
export const playIndex = (index: number, start?: number) =>
	invoke<void>('play_index', { index, start });
/** Play the current track's `counterpart` from the same position. Resolves once it plays. */
export const switchVersion = () => invoke<void>('switch_version');
/** Remove an upcoming track from the queue (a guest's goes to the host if the room allows it). */
export const removeFromQueue = (index: number) => invoke<void>('remove_from_queue', { index });
/** Drag-to-reorder: move the upcoming queue item at `from` to index `to` (both past the playing
 * track — the history and the playing row don't move). */
export const moveInQueue = (from: number, to: number) =>
	invoke<void>('move_in_queue', { from, to });
/**
 * "Play next": insert tracks right behind the playing one, behind any earlier "Play next" adds.
 * `from` is the album/playlist they came from.
 */
export const playNext = (items: SongItem[], from?: string) =>
	invoke<void>('play_next', { items, from });
/**
 * "Add to queue": the tracks go at the tail of the queue, behind the rest of the playing album or
 * playlist and anything added before, ahead of autoplay (#369). On a radio they go ahead of the
 * generated tracks instead. `continuation` is the source page's next-page token: the backend walks
 * the rest of a long playlist into the queue in the background.
 */
export const addToQueue = (items: SongItem[], from?: string, continuation?: string) =>
	invoke<void>('add_to_queue', { items, from, continuation });
/** Clear every upcoming track added by hand, with Play next or Add to queue. */
export const clearQueued = () => invoke<void>('clear_queued');
export const nextTrack = () => invoke<void>('next_track');
export const prevTrack = () => invoke<void>('prev_track');
/** Put back the queue a click replaced, at the track and position it was left at. Previous does
 *  this too, but only from the top of a track. */
export const backToPrevious = () => invoke<void>('back_to_previous');
export const toggleShuffle = () => invoke<void>('toggle_shuffle');
/** Set the playing queue's shuffle outright (the page shuffle menu), rather than cycling it. */
export const setShuffle = (mode: 'off' | 'on' | 'dynamic') => invoke<void>('set_shuffle', { mode });
export const setRepeat = (mode: RepeatMode) => invoke<void>('set_repeat', { mode });
export const togglePause = () => invoke<void>('toggle_pause');
export const seek = (position: number) => invoke<void>('seek', { position });
export const setVolume = (volume: number) => invoke<void>('set_volume', { volume });
export const setKaraoke = (enabled: boolean) => invoke<void>('set_karaoke', { enabled });
/** Microsoft's permalink for the latest x64 VC++ runtime (karaoke's ONNX Runtime needs >= 14.44). */
export const VC_REDIST_URL = 'https://aka.ms/vc14/vc_redist.x64.exe';
/** The permanent invite: it hands out the User role, a member's own invite doesn't. */
export const DISCORD_URL = 'https://discord.gg/jWWydPV3FF';
export type KaraokeDevice = 'auto' | 'cpu' | 'gpu';
export type KaraokeModelId = 'light' | 'balanced' | 'best';

export interface ModelStatus {
	installed: boolean;
	downloading: boolean;
	sizeBytes: number;
	path?: string;
	model?: KaraokeModelId;
}
export type KaraokeUnavailableReason =
	| 'not_installed'
	| 'corrupt'
	| 'vc_runtime'
	| 'load_failed'
	| 'proxy'
	| 'stopped';
export type KaraokeErrorCode = 'incomplete_download' | 'failed';
export interface KaraokeEngineStatus {
	enabled: boolean;
	modelInstalled: boolean;
	cacheBytes: number;
	/** From the last attempt to turn karaoke on; nothing is probed just to answer. */
	availability: 'ready' | 'needs-model' | 'unavailable';
	reason?: KaraokeUnavailableReason;
	processor?: 'gpu' | 'cpu';
	device: KaraokeDevice;
	gpuSupported: boolean;
	/** Windows only: elsewhere Auto could only ever mean the processor. */
	autoSupported: boolean;
	model?: KaraokeModelId;
}
export interface KaraokeStatusEvent {
	videoId: string;
	state: 'off' | 'needs-model' | 'preparing' | 'ready' | 'error' | 'too-long';
	progress?: number;
	code?: KaraokeErrorCode;
	message?: string;
	model?: KaraokeModelId;
}
export interface KaraokeQueueSlot {
	videoId: string;
	state: 'ready' | 'preparing' | 'queued' | 'error';
	progress?: number;
}
export interface KaraokeQueueEvent {
	slots: KaraokeQueueSlot[];
}
export type KaraokeModelErrorCode = 'network' | 'verify' | 'disk' | 'failed';

export type KaraokeModelEvent =
	| { model: KaraokeModelId; state: 'downloading'; downloaded: number; total: number }
	| { model: KaraokeModelId; state: 'ready' }
	| { model: KaraokeModelId; state: 'cancelled' }
	| { model: KaraokeModelId; state: 'error'; code: KaraokeModelErrorCode }
	| { model: KaraokeModelId; state: 'deleted' };

export const karaokeModelStatus = (model?: KaraokeModelId) => invoke<ModelStatus>('karaoke_model_status', model ? { model } : {});
export const karaokeModelDownload = (model: KaraokeModelId) => invoke<void>('karaoke_model_download', { model });
export const karaokeModelCancel = () => invoke<void>('karaoke_model_cancel');
export const karaokeModelDelete = (model: KaraokeModelId) => invoke<void>('karaoke_model_delete', { model });
export const karaokeModelGet = () => invoke<KaraokeModelId>('karaoke_model_get');
export const karaokeModelSet = (model: KaraokeModelId) => invoke<KaraokeModelId>('karaoke_model_set', { model });
export const karaokeDeviceGet = () => invoke<KaraokeDevice>('karaoke_device_get');
export const karaokeDeviceSet = (device: KaraokeDevice) => invoke<KaraokeDevice>('karaoke_device_set', { device });
export const karaokeEngineStatus = () => invoke<KaraokeEngineStatus>('karaoke_engine_status');
export const karaokeClearCache = () => invoke<void>('karaoke_clear_cache');
export const karaokeCacheLimitMb = () => invoke<number>('karaoke_cache_limit_mb');
export const karaokeSetCacheLimitMb = (mb: number) => invoke<number>('karaoke_set_cache_limit_mb', { mb });
export const karaokeRetryFailed = (): Promise<void> => invoke<void>('karaoke_retry_failed');
export interface Reverb {
	enabled: boolean;
	preset: number;
	dry: number;
	wet: number;
	decay: number;
	preDelay: number;
	damping: number;
	reflections: number;
}
// Lives with the presets, which a Node self-check imports without this module's Tauri imports.
export { DEFAULT_REVERB } from './effect-presets';
/** Session-only tempo, pitch, and independent reverb controls. */
export const setPlaybackParams = (speed: number, semitones: number, reverb: Reverb) =>
	invoke<void>('set_playback_params', { speed, semitones, reverb });
/** The lyrics pages' session-only hold on crossfade (#694); the setting is untouched. */
export const setCrossfadeHold = (on: boolean) => invoke<void>('set_crossfade_hold', { on });
export const onPlaybackParams = (cb: (p: { speed: number; semitones: number; reverb: Reverb }) => void) =>
	listen<{ speed: number; semitones: number; reverb: Reverb }>('playback-params', (e) => cb(e.payload));
export const getQueue = () => invoke<QueueState>('get_queue');
/** A `limusicvideo://` URL for the track's music video, or null when there isn't one. `maxHeight`
 *  caps the picture at what the box on screen can actually show. The bytes are proxied through
 *  Rust; the webview never sees a googlevideo URL. */
export const videoStream = (videoId: string, maxHeight: number) =>
	invoke<string | null>('video_stream', { videoId, maxHeight });

/** Drop the backend's memory of this track's video URL, after the element failed to load it. */
export const forgetVideoStream = (videoId: string) =>
	invoke<void>('forget_video_stream', { videoId });

/** Linux and Windows: where the page's hole for the music video is (`[x, y, w, h]`, CSS pixels,
 *  relative to the viewport), or null when there is none. mpv draws the picture there, under the
 *  webview. Resolves whether the picture is up; `false` for a rect means it never will be (no
 *  surface), so fall back to the `<video>` element. `dpr` carries the page zoom to Windows. */
export const nativeVideoRect = (rect: [number, number, number, number] | null) =>
	invoke<boolean>('native_video_rect', { rect, dpr: devicePixelRatio, vw: innerWidth });

/** Linux and Windows: the newest small frame of mpv's picture other than `after`, for the ambient
 *  light, as `[seq, w, h]` little-endian u32s and then RGBA rows bottom-up. Empty when there is no
 *  new one (Linux waits a quarter second for it). Asking is also what keeps Rust grabbing them
 *  (nativevideo.rs; on Windows each ask is one grab, nativevideo_windows.rs).
 *  An ArrayBuffer, except once Tauri has fallen back from its custom protocol to postMessage (it
 *  does for the rest of the page's life after any IPC fetch fails): raw bytes then arrive as a
 *  plain array of numbers. */
export const ambientFrame = (after: number) =>
	invoke<ArrayBuffer | number[]>('ambient_frame', { after });

/** What the event stream already reported, for a webview that started after it did. */
export interface PlaybackSnapshot {
	speed: number;
	semitones: number;
	reverb: Reverb;
	now: NowPlaying | null;
	paused: boolean;
	position: number;
	duration: number;
	/** The level restored from last run (or the one another window already set). */
	volume: number;
}
export const getPlayback = () => invoke<PlaybackSnapshot>('get_playback');

// --- settings (context/11) -----------------------------------------------------------------
export const getSettings = () => invoke<Record<string, string>>('get_settings');
export const setSetting = (key: string, value: string) =>
	invoke<void>('set_setting', { key, value });
/** Streamable client keys for the "disabled clients" setting. */
export const getStreamClients = () => invoke<string[]>('get_stream_clients');
/** Wipe both cache tiers (URL cache + mpv on-disk audio cache). */
export const clearCaches = () => invoke<void>('clear_caches');
/** Bytes on disk by kind, for Settings > Data & storage (#705). */
export type StorageUsage = Record<'library' | 'audio' | 'karaoke' | 'models' | 'web' | 'other', number>;
export const storageUsage = () => invoke<StorageUsage>('storage_usage');
/** Set the app icon to a PNG the user picked, or restore the bundled one with `null` (#173). */
export const setAppIcon = (path: string | null) => invoke<void>('set_app_icon', { path });
/** Path to the custom app icon, granted to the asset protocol. `null` when the bundled one is in use. */
export const appIconPath = () => invoke<string | null>('app_icon_path');

/** Grant the webview a URL for one font file the user picked, so `@font-face` can load it. */
export const allowFontFile = (path: string) => invoke<void>('allow_font_file', { path });

// --- global hotkeys -------------------------------------------------------------------------
export interface HotkeysConfig {
	enabled: boolean;
	bindings: Record<string, string>;
	target_playlist_id?: string | null;
	target_playlist_name?: string | null;
	notify_playlist_toggle?: boolean;
}

export interface HotkeyRegisterResult {
	success: boolean;
	config: HotkeysConfig;
	errors: Record<string, string>;
}

export const getGlobalHotkeys = () => invoke<HotkeysConfig>('get_global_hotkeys');
/** Null off Wayland. `program` is what a desktop key binding runs with `--hotkey <action>`. */
export const globalHotkeysOnWayland = () =>
	invoke<{ program: string; hyprland: boolean } | null>('global_hotkeys_on_wayland');
export const setGlobalHotkeys = (config: HotkeysConfig) =>
	invoke<HotkeyRegisterResult>('set_global_hotkeys', { config });
export const resetGlobalHotkeys = () => invoke<HotkeyRegisterResult>('reset_global_hotkeys');

/** One published release: the GitHub release description, verbatim markdown. */
export interface ReleaseNote {
	version: string;
	/** `YYYY-MM-DD` */
	date: string;
	body: string;
}
/** Changelog for Settings > About, from the GitHub releases API (cached in Rust per run). */
export const releaseNotes = () => invoke<ReleaseNote[]>('release_notes');
/** False on Linux builds that aren't the AppImage (.rpm, the AUR package): they update through the
 *  package manager, so the UI offers a download link instead of an install button. */
export const canSelfUpdate = () => invoke<boolean>('can_self_update');
/** The updater plugin's `check()` against the beta channel's manifest, as the metadata the
 *  plugin's `Update` class is built from. `null` when this build is what the channel offers. */
export const checkBetaUpdate = () =>
	invoke<ConstructorParameters<typeof import('@tauri-apps/plugin-updater').Update>[0] | null>(
		'check_beta_update'
	);
/** The new Limusic's beta for this system (native.rs, D119): `null` when its channel has none.
 *  `canSwitch` false (a package or dev build): offer `url`, the installer, as a download. */
export type NativeOffer = { version: string; url: string; canSwitch: boolean };
export const nativeOffer = () => invoke<NativeOffer | null>('native_offer');
/** Install the new Limusic in this app's place and start it; this app quits on success. Rejects
 *  with `{ selfCheck, detail }`: `selfCheck` when the download does not run here, nothing replaced. */
export const tryNative = () => invoke<void>('try_native');
export const onNativeProgress = (cb: (percent: number) => void): Promise<UnlistenFn> =>
	listen<number>('native-progress', (e) => cb(e.payload));
/** Open an http(s) link in the real browser, never in the webview itself. */
export const openExternal = (url: string) => invoke<void>('open_external', { url });
/** Real quit (not close-to-tray). Same path as the tray's Quit item. */
export const quitApp = () => invoke<void>('quit_app');

/** Environment + the redacted tail of `limusic.log`, for pasting into a bug report. */
export const diagnostics = () => invoke<string>('diagnostics');
/** Just the environment block, for prefilling the GitHub bug form. */
export const diagnosticsSummary = () => invoke<string>('diagnostics_summary');
/** The same text, written to a path the user picked in a save dialog. */
export const saveDiagnostics = (path: string) => invoke<void>('save_diagnostics', { path });

// --- auth (context/15) ---------------------------------------------------------------------
export const getAccount = () => invoke<Account>('get_account');
export const getAccountIdentities = () =>
	invoke<AccountIdentity[]>('get_account_identities');
export const switchAccount = (selectionKey: string) =>
	invoke<Account>('switch_account', { selectionKey });
export const signOut = () => invoke<void>('sign_out');
/**
 * Open the in-app Google sign-in webview (context/15 Path A). Result arrives via onAuthChanged.
 * With `addAccount`, Google's AddSession screen is used so a second account can be added even
 * while the webview already holds a Google session.
 */
export const loginWebview = (addAccount = false) => invoke<void>('login_webview', { addAccount });
/** Saved Google accounts for the account menu (display fields only). */
export const getGoogleAccounts = () => invoke<SavedAccount[]>('get_google_accounts');
/** Activate a saved account without a Google re-login. Fails if its stored session expired. */
export const switchGoogleAccount = (id: string) =>
	invoke<Account>('switch_google_account', { id });
/** Delete a saved account; removing the active one signs out. */
export const removeGoogleAccount = (id: string) => invoke<void>('remove_google_account', { id });

// --- mini player (Rust mini.rs) ---------------------------------------------------------------
/** Hide the app to the tray and open the floating widget (a second window running this same SPA). */
export const openMini = () => invoke<void>('open_mini');
/** Close the widget and bring the app back. */
export const closeMini = () => invoke<void>('close_mini');
/** Shrink the widget to its compact size, or back (#301). Remembered for the next open. */
export const setMiniCompact = (compact: boolean) => invoke<void>('set_mini_compact', { compact });

// --- browse / library (context/08) ---------------------------------------------------------
/** `params` is a `HomeChip.params` token — omit for the unfiltered feed. */
export const getHome = (params?: string) => invoke<HomePage>('get_home', { params });
/** Home's Live section: broadcasts on air from official artist channels, most watched first (#424). */
export const getLiveNow = () => invoke<BrowseItem[]>('get_live_now');
export const getHomeMore = (token: string) => invoke<HomePage>('get_home_more', { token });

/** A comment's author. `channel_id` and `avatar` are absent when YouTube omitted them. */
export interface CommentAuthor {
	name: string;
	channel_id?: string;
	avatar?: string;
	verified: boolean;
	is_creator: boolean;
	is_artist: boolean;
}

/** One comment. Counts and the time are YouTube's own display strings ("2.4M", "6 years ago"),
 *  shown as they come: they are not numbers and not in the app's language. */
export interface Comment {
	id: string;
	text: string;
	author: CommentAuthor;
	published?: string;
	/** The count as it reads for the viewer's current vote. */
	like_count?: string;
	/** The count if the viewer has not liked it / has. Swap between these, never add to one. */
	like_count_notliked?: string;
	like_count_liked?: string;
	/** The viewer's vote; absent when read anonymously. */
	vote?: CommentVote;
	/** What the viewer can do to this comment now; the vote buttons go by this alone. */
	actions: CommentAction[];
	reply_count?: string;
	hearted: boolean;
	pinned: boolean;
	/** The viewer's own comment. */
	own: boolean;
	/** What the edit dialog pre-fills, when the response had it plainly; edit `text` otherwise. */
	edit_text?: string;
	/** What the viewer can write on it, as the response offered. Empty signed out. */
	writes: CommentWrite[];
	/** The reply box's placeholder, if the response sent one. */
	reply_placeholder?: string;
}

export type CommentWrite = 'reply' | 'edit' | 'delete';

export type CommentVote = 'neutral' | 'liked' | 'disliked';
export type CommentAction = 'like' | 'unlike' | 'dislike' | 'undislike';

export interface CommentThread {
	comment: Comment;
	/** Loads this thread's replies (`getCommentReplies`); absent when there is nothing to fetch. */
	replies_token?: string;
	/** Replies that arrived with the thread, nested levels already flattened. */
	replies: Comment[];
}

export interface CommentSort {
	key: 'top' | 'newest';
	selected: boolean;
	/** Pass to `getCommentsMore` to reload the comments in this order. */
	token: string;
}

export interface CommentsHeader {
	/** The short count ("7.8K"). */
	count_text?: string;
	sorts: CommentSort[];
	/** The comment box. Present only when the response carried a way to post (signed in). */
	composer?: { placeholder?: string };
}

/** `disabled` covers both "turned off" and "could not be read": either way, nothing to show. */
export type CommentsState = 'ok' | 'empty' | 'disabled';

export interface CommentsPage {
	/** First page and sort switches only. */
	header?: CommentsHeader;
	threads: CommentThread[];
	/** Next page of top-level comments; absent is the end of the list. */
	continuation?: string;
	state: CommentsState;
}

export interface CommentReplies {
	replies: Comment[];
	continuation?: string;
}

/** What a comment looks like after YouTube accepted an action on it. */
export interface CommentActionOutcome {
	vote: CommentVote;
	actions: CommentAction[];
}

/** Why a comments command failed: `CommentsError` in `src-tauri/src/commands.rs`. */
const COMMENTS_ERROR_KINDS = ['account_changed', 'busy', 'rejected', 'gone', 'uncertain', 'failed'] as const;
export type CommentsErrorKind = (typeof COMMENTS_ERROR_KINDS)[number];

/** The kind out of whatever a comments command rejected with; anything unrecognised is `failed`. */
export const commentsErrorKind = (e: unknown): CommentsErrorKind =>
	typeof e === 'string' && (COMMENTS_ERROR_KINDS as readonly string[]).includes(e)
		? (e as CommentsErrorKind)
		: 'failed';

export const getComments = (videoId: string) => invoke<CommentsPage>('get_comments', { videoId });
/** The next page of comments, or the same comments in another order (a sort token). */
export const getCommentsMore = (token: string) =>
	invoke<CommentsPage>('get_comments_more', { token });
export const getCommentReplies = (token: string) =>
	invoke<CommentReplies>('get_comment_replies', { token });
/** Like, unlike, dislike or undislike one comment; only an action in its `actions`. */
export const commentAction = (commentId: string, action: CommentAction) =>
	invoke<CommentActionOutcome>('comment_action', { commentId, action });
/** Post a top-level comment on `videoId`, the track whose comments are shown (needs the header's
 *  `composer`; refused if it was read for another track). Resolves with the posted comment when
 *  YouTube's answer carried it, otherwise `null`. */
export const commentCreate = (videoId: string, text: string) =>
	invoke<CommentThread | null>('comment_create', { videoId, text });
/** Reply to a comment that offers `reply`. Resolves with the reply as for `commentCreate`. */
export const commentReply = (commentId: string, text: string) =>
	invoke<Comment | null>('comment_reply', { commentId, text });
/** Replace the text of one of the viewer's own comments (one that offers `edit`). */
export const commentEdit = (commentId: string, text: string) =>
	invoke<void>('comment_edit', { commentId, text });
/** Delete one of the viewer's own comments (one that offers `delete`). */
export const commentDelete = (commentId: string) => invoke<void>('comment_delete', { commentId });
/**
 * On Repeat is the app's own playlist (Rust builds it from this machine's play counts), so its
 * title and subtitle are our English rather than YouTube's, and Rust cannot translate them: the
 * UI language lives in the webview's localStorage and never reaches it. Relabelled here, on the
 * way in, because every surface that draws the tile reads it from one of these two calls.
 */
const relabelOnRepeat = (item: BrowseItem): BrowseItem =>
	item.id !== ON_REPEAT_ID
		? item
		: {
				...item,
				title: t('library.on_repeat'),
				// The count is Rust's leading number ("20 songs"); left alone if it ever isn't.
				subtitle: Number.isNaN(parseInt(item.subtitle ?? '', 10))
					? item.subtitle
					: t('library.songs_count', { count: parseInt(item.subtitle!, 10) })
			};

/** Same reason as On Repeat: Rust's "12 songs" on a playlist kept on this machine. */
const relabelLocal = (item: BrowseItem): BrowseItem => {
	if (!isLocalPlaylist(item.id)) return relabelOnRepeat(item);
	const count = parseInt(item.subtitle ?? '', 10);
	if (Number.isNaN(count)) return item;
	return {
		...item,
		subtitle:
			count === 1
				? t('library.local_playlist_subtitle_one')
				: t('library.local_playlist_subtitle', { count })
	};
};

/** Every playlist in the library: On Repeat, the ones on this machine, then the account's. */
export const getLibrary = () =>
	invoke<BrowseItem[]>('get_library').then((items) => items.map(relabelLocal));
/** Just the playlists on this machine. SQLite only, so it answers offline and signed out. */
export const getLocalPlaylists = () =>
	invoke<BrowseItem[]>('local_playlists').then((items) => items.map(relabelLocal));
export const getLibraryAlbums = () => invoke<BrowseItem[]>('get_library_albums');
export const getLibraryArtists = () => invoke<BrowseItem[]>('get_library_artists');
/** Library ▸ Artists ▸ Subscriptions: the channels the account subscribes to. */
export const getLibrarySubscriptions = () => invoke<BrowseItem[]>('get_library_subscriptions');
export const getUploadAlbums = () => invoke<BrowseItem[]>('get_upload_albums');
/**
 * The account's YouTube Music play history, in YouTube's own day buckets (Today, Yesterday, …).
 * Empty when signed out.
 */
export const getHistory = () => invoke<HistoryGroup[]>('get_history');
/**
 * `sort` asks YouTube to order the tracks; omit it to get whatever order the account already has
 * the list in, which is the one a fresh visit wants (it is what YouTube Music would show).
 */
export const getPlaylist = (id: string, sort?: ServerSort, desc?: boolean) =>
	invoke<PlaylistPage>('get_playlist', { id, sort, desc }).then((page) =>
		id !== ON_REPEAT_ID
			? page
			: {
					...page,
					title: t('library.on_repeat'),
					subtitle: t('library.on_repeat_subtitle', { count: page.items.length })
				}
	);
/**
 * Store a sort order on a playlist, so YouTube Music and every other client show it the same way.
 * Only for a list whose `sortMenu.editable` is true.
 */
export const setPlaylistSort = (playlistId: string, sort: ServerSort) =>
	invoke<void>('set_playlist_sort', { playlistId, sort });
/** With `total` (the playlist's track count) it fetches several pages at once, for a walk that wants
 *  the whole list. Without it, one page. */
export const getPlaylistMore = (token: string, total?: number) =>
	invoke<PlaylistContinuation>('get_playlist_more', { token, total });
/** `token` is `PlaylistPage.suggestions`, the last batch's `refresh`, or nothing at all. */
export const getPlaylistSuggestions = (playlistId: string, token?: string) =>
	invoke<PlaylistSuggestions>('get_playlist_suggestions', { playlistId, token });
/**
 * videoId → the ids of the playlists you own that hold it. Read straight from local SQLite, so it
 * answers instantly and is empty until `syncPlaylistIndex` has filled it in at least once.
 */
export const playlistIndex = () => invoke<Record<string, string[]>>('playlist_index');
/**
 * Re-walk your own playlists and answer with the rebuilt map. Skips the crawl while the stored one
 * is still inside its window, so calling this on every launch is cheap.
 */
export const syncPlaylistIndex = () => invoke<Record<string, string[]>>('sync_playlist_index');
/** The library playlists the last `syncPlaylistIndex` crawl found you can't edit: saved ones that
 *  belong to someone else. Empty until that crawl has run. */
export const readonlyPlaylists = () => invoke<string[]>('readonly_playlists');
/**
 * videoId → times played, from the local listening history, over the trailing window On Repeat uses
 * (a month). A videoId that isn't in the map has not been played inside the window.
 */
export const getPlayCounts = () => invoke<Record<string, number>>('play_counts');

/** The stats page's lists (#396): times played and seconds heard, inside the window. */
export interface TopSong {
	song: SongItem;
	plays: number;
	secs: number;
}
export interface TopArtist {
	name: string;
	/** Their channel (`UC…`) or a local artist (`LOCALARTIST:…`); null when the credit links none. */
	id: string | null;
	/** The cover of their most-heard song, for when there's no photo. */
	thumbnail: string | null;
	plays: number;
	secs: number;
}
export interface TopAlbum {
	id: string;
	title: string;
	artist: string;
	thumbnail: string | null;
	plays: number;
	secs: number;
}
/** Everything the stats page shows for one window, counted on this device. */
export interface ListeningStats {
	secs: number;
	/** Seconds in the window of the same length just before this one; null for all time. */
	prevSecs: number | null;
	plays: number;
	songs: number;
	/** Songs played for the first time ever inside the window. */
	newSongs: number;
	artists: number;
	/** Seconds per local day (`2026-10-17`), oldest first, days with nothing left out. */
	days: [string, number][];
	/** Seconds per local weekday (0 = Sunday) and hour: `hours[day * 24 + hour]`. */
	hours: number[];
	topSongs: TopSong[];
	topArtists: TopArtist[];
	topAlbums: TopAlbum[];
	/** The first song heard in the window and when (unix secs). The Recap opens on it. */
	firstSong: { song: SongItem; at: number } | null;
	/** Unix secs of the oldest play on record; null when nothing has been counted yet. */
	firstAt: number | null;
	/** Days in a row with a play, up to today, and the longest run ever. Whole history. */
	streak: number;
	bestStreak: number;
}
/** `since`: unix secs where the window starts, 0 for all time. It ends at `until`, or now. `top`:
 *  how many top songs to answer (10 by default, at most 100). */
export const listeningStats = (since: number, until?: number, top?: number) =>
	invoke<ListeningStats>('listening_stats', { since, until, top });
/** The Recap's listening clock: the three songs played most in `[since, until)` at a local hour
 *  from `from` up to `to` (round past midnight when `from` is the larger). */
export const recapHourSongs = (since: number, until: number, from: number, to: number) =>
	invoke<TopSong[]>('recap_hour_songs', { since, until, from, to });
/** The Recap's song of the year, day by day: its plays per local day (`2026-10-17`) in
 *  `[since, until)`, oldest first, days without one left out. */
export const recapSongDays = (videoId: string, since: number, until: number) =>
	invoke<[string, number][]>('recap_song_days', { videoId, since, until });
/** The Recap's share card (a PNG) through a save dialog; `false` when it was cancelled. */
export const saveRecapCard = (png: Uint8Array, name: string) =>
	invoke<boolean>('save_recap_card', png, { headers: { 'x-file-name': encodeURIComponent(name) } });
/** The Recap's share card onto the clipboard as an image. */
export const copyRecapCard = (png: Uint8Array) => invoke<void>('copy_recap_card', png);
/** The Recap's soundtrack: `videoId` from `at` seconds on a preview player of its own, which no
 *  queue, stat, scrobble or watch history sees. */
export const previewPlay = (videoId: string, isUpload: boolean, durationSecs: number, at: number) =>
	invoke<void>('preview_play', { videoId, isUpload, durationSecs, at });
export const previewStop = () => invoke<void>('preview_stop');
/** The soundtrack's own level, 0-100. The main player's volume is left alone. */
export const previewVolume = (volume: number) => invoke<void>('preview_volume', { volume });
/** The `limit` most played artists of all time, on the stats page's counts. Home's Familiar Artists. */
export const topArtists = (limit: number) => invoke<TopArtist[]>('top_artists', { limit });
/** Forget every counted play. On Repeat empties with it. */
export const clearListeningHistory = () => invoke<void>('clear_listening_history');
/**
 * `start`: the clicked track index, or `null` for "just play it" (random opener under shuffle).
 * `sourceId`: the page's playlist/album playlist id — makes autoplay continue with that
 * context's radio (omit to fall back to song radio seeded from the queue's last track).
 * `sourceName`: the page title, for the queue panel's "Next from" header.
 * `shuffle`: turn shuffle on for this queue — pass items in their real order, Rust shuffles.
 */
export const playPlaylist = (
	items: SongItem[],
	start: number | null,
	sourceId?: string,
	sourceName?: string,
	shuffle?: boolean,
	continuation?: string,
	/** The page shuffle menu's pick: true for dynamic shuffle, false for plain. Omitted, sticky
	 *  shuffle decides. */
	dynamic?: boolean
) =>
	invoke<void>('play_playlist', { items, start, sourceId, sourceName, shuffle, continuation, dynamic });
/**
 * Start a radio: an endless YouTube-generated queue seeded on this item. `id` is the videoId
 * (song) or browseId/playlistId (everything else) — Rust resolves it to a radio playlist, so the
 * UI never builds one. `name` titles the queue ("<name> Radio").
 *
 * A song radio on the track that's already playing splices in behind it (no re-buffer); every
 * other case replaces the queue. Rejects when YouTube has no radio for the item.
 */
/** `start` (seconds) only applies to a song radio: the seed song opens at that offset. */
export const startRadio = (
	kind: 'song' | 'artist' | 'album' | 'playlist',
	id: string,
	name?: string,
	start?: number
) => invoke<void>('start_radio', { kind, id, name, start });
export const getAlbum = (id: string) => invoke<AlbumPage>('get_album', { id });
export const getArtist = (id: string) => invoke<ArtistPage>('get_artist', { id });
/** Other artists' releases this one is featured on (#456). `songsId` is the page's `topSongsId`. */
export const getArtistAppearsOn = (id: string, songsId: string) =>
	invoke<BrowseItem[]>('get_artist_appears_on', { id, songsId });
/** A Moods & Genres tile. `params` browses `MOODS_CATEGORY_ID` into that mood's playlists. */
export interface Mood {
	title: string;
	params: string;
	/** YouTube's own colour for the tile, `#rrggbb`. */
	color: string;
}
export interface MoodSection {
	title: string;
	items: Mood[];
}
export const MOODS_CATEGORY_ID = 'FEmusic_moods_and_genres_category';
export const getMoods = () => invoke<MoodSection[]>('get_moods');
/** A cover per tile (the first playlist in its category), keyed by the tile's `params`. */
export const getMoodArt = (params: string[]) =>
	invoke<Record<string, string>>('get_mood_art', { params });
export const getBrowseGrid = (id: string, params?: string) =>
	invoke<BrowseItem[]>('get_browse_grid', { id, params });

// --- local music (local.rs) ------------------------------------------------------------------
/** Rescan the watched folders. Cheap when nothing changed (one stat per file). */
export const getLocalLibrary = () => invoke<LocalLibrary>('get_local_library');
export const addLocalFolder = (path: string) => invoke<LocalLibrary>('add_local_folder', { path });
export const removeLocalFolder = (path: string) =>
	invoke<LocalLibrary>('remove_local_folder', { path });

// --- blocked artists (blocked.rs, plan 046) ---------------------------------------------------
/** One entry in the block list. `id` is the channel browseId when the blocked row linked one. */
export interface BlockedArtist {
	id?: string;
	name: string;
}
export const getBlockedArtists = () => invoke<BlockedArtist[]>('get_blocked_artists');
/** Blocks the artist and returns the new list. Rust also drops them out of the live queue. */
export const blockArtist = (id: string | undefined, name: string) =>
	invoke<BlockedArtist[]>('block_artist', { id, name });
/** `key` is the entry's channel id when it has one, else its name. */
export const unblockArtist = (key: string) => invoke<BlockedArtist[]>('unblock_artist', { key });

// --- write actions (context/01 ✎) ----------------------------------------------------------
/** Like, dislike, or clear the rating. YouTube's three states are mutually exclusive, so a dislike
 *  un-likes in the same call. */
export const rate = (videoId: string, rating: Rating) => invoke<void>('rate', { videoId, rating });
/** What `addToPlaylist` rejects with when the playlist belongs to someone else. */
export const PLAYLIST_NOT_EDITABLE = 'not_editable';
/** `false` = the playlist already had this track, so YouTube added nothing. */
export const addToPlaylist = (playlistId: string, videoId: string, allowDuplicates = false) =>
	invoke<boolean>('add_to_playlist', { playlistId, videoId, allowDuplicates });
export const removeFromPlaylist = (playlistId: string, videoId: string, setVideoId: string) =>
	invoke<void>('remove_from_playlist', { playlistId, videoId, setVideoId });

/** Bulk removal: one request, all or nothing. `tracks` is [videoId, setVideoId] per row. */
export const removeManyFromPlaylist = (playlistId: string, tracks: [string, string][]) =>
	invoke<void>('remove_many_from_playlist', { playlistId, tracks });
/** Move a playlist row in front of another one (`beforeSetVideoId`), or to the end when null. */
export const moveInPlaylist = (playlistId: string, setVideoId: string, beforeSetVideoId: string | null) =>
	invoke<void>('move_in_playlist', { playlistId, setVideoId, beforeSetVideoId });
/** `local` keeps it on this machine instead of the account, the only kind there is signed out.
 *  Answers the new id: a `LOCALPLAYLIST:` browseId for a local one, YouTube's playlist id else. */
export const createPlaylist = (title: string, local = false) =>
	invoke<string>('create_playlist', { title, local });
/** Open a playlist you own to collaborators, or close it. Opening answers a fresh invite link.
 *  `makeUnlisted`: it is private, which takes no collaborators, so it goes unlisted first. */
export const setPlaylistCollaboration = (playlistId: string, enabled: boolean, makeUnlisted = false) =>
	invoke<string | null>('set_playlist_collaboration', { playlistId, enabled, makeUnlisted });
/** Another invite link for a playlist already open to collaborators. Never closes it. */
export const getPlaylistInviteLink = (playlistId: string) =>
	invoke<string>('playlist_invite_link', { playlistId });
/** Join a collaborative playlist with the `jct` token from its invite link. `false`: YouTube
 *  refused it the way it refuses a collaborator already in, which only the library can confirm. */
export const joinPlaylistCollaboration = (playlistId: string, token: string) =>
	invoke<boolean>('join_playlist_collaboration', { playlistId, token });
/** What the collaboration commands reject with, codes the UI words: YouTube wouldn't open the
 *  playlist; it wouldn't and the playlist was left unlisted; the invite link no longer works. */
export const COLLAB_REFUSED = 'collab_refused';
export const COLLAB_LEFT_UNLISTED = 'collab_left_unlisted';
export const INVITE_INVALID = 'invite_invalid';
/** Add whole songs to a playlist on this machine, in one write. Answers per song whether it went
 *  in: `false` means the playlist already had it. Local files are fine here. */
export const addToLocalPlaylist = (playlistId: string, items: SongItem[]) =>
	invoke<boolean[]>('add_to_local_playlist', { playlistId, items });
/** Name / description / visibility, from the "Edit playlist" dialog. Leave a field out and
 *  YouTube is never told about it, so an untouched one can't be overwritten. */
export const editPlaylistDetails = (
	playlistId: string,
	changes: { name?: string; description?: string; privacy?: 'PUBLIC' | 'UNLISTED' | 'PRIVATE' }
) => invoke<void>('edit_playlist_details', { playlistId, ...changes });
/** Custom playlist artwork. `path` is a file the user picked; `null` drops it. Answers where the
 *  local copy went, and on a removal the thumbnail YouTube rebuilt from the tracks (that one is
 *  worth waiting for: YouTube's own thumbnail is the cover being removed until it lands). */
export const setPlaylistCover = (playlistId: string, path: string | null) =>
	invoke<{ cover?: string; thumbnail?: string }>('set_playlist_cover', { playlistId, path });
export const deletePlaylist = (playlistId: string) =>
	invoke<void>('delete_playlist', { playlistId });
export const subscribe = (channelId: string, subscribed: boolean) =>
	invoke<void>('subscribe', { channelId, subscribed });
/** Add a song to Library ▸ Songs, or take it out. `token` is `SongItem.library.add_token` /
 *  `.remove_token`; YouTube mints them per row, so they come from the list the song was shown in. */
export const setSongSaved = (token: string) => invoke<void>('set_song_saved', { token });
/** Save an album to the library (or remove it). `playlistId` is `AlbumPage.playlistId`. */
export const setAlbumSaved = (playlistId: string, saved: boolean) =>
	invoke<void>('set_album_saved', { playlistId, saved });

// --- Spotify import (spotify.rs, import.rs, #375) ----------------------------------------------
// Rejections are short codes (`private`, `busy`, ...) worded by `importError` in import.svelte.ts.

export type ImportTier = 'pending' | 'matched' | 'check' | 'missing';
export type ImportPhase = 'matching' | 'review' | 'creating' | 'done' | 'failed' | 'cancelled';
/** `liked` is Liked Songs, named in the user's language on this side. */
export type ImportListKind = 'playlist' | 'album' | 'liked';

export interface ImportListPreview {
	kind: ImportListKind;
	name: string;
	owner?: string | null;
	cover?: string | null;
	count: number;
	/** Rows that aren't songs (podcast episodes), left out. */
	skipped: number;
	/** Spotify only let the first 100 tracks be read. */
	truncated: boolean;
}
export interface ImportPreview {
	lists: ImportListPreview[];
}
export interface ImportResult {
	kind: ImportListKind;
	name: string;
	/** The browse id to open: `VL…`, or `LOCALPLAYLIST:<n>` on this device. */
	id: string;
	local: boolean;
	added: number;
	missing: number;
	removed: number;
}
export interface ImportSnapshot {
	/** The job's generation: newer jobs, higher numbers. */
	gen: number;
	phase: ImportPhase;
	/** Distinct tracks across every list being imported. */
	total: number;
	done: number;
	matched: number;
	check: number;
	missing: number;
	/** `linked`: read off a link, so it can be kept up to date with Spotify. */
	lists: {
		kind: ImportListKind;
		name: string;
		count: number;
		cover?: string | null;
		linked: boolean;
	}[];
	/** The last few tracks matched, newest first. */
	recent: { title: string; artists: string; tier: ImportTier; thumbnail?: string | null }[];
	/** While creating: steps done, steps in all. */
	step: [number, number];
	/** Pausing to stay within the hourly search budget: the unix second it goes on. */
	waitingUntil?: number | null;
	message?: string | null;
	results: ImportResult[];
	/** Set when this is an "Update from Spotify" of that playlist rather than an import. */
	update?: string | null;
	/** An update the background check started, not the user. */
	auto: boolean;
}
export interface ImportRow {
	key: string;
	title: string;
	artists: string;
	album?: string | null;
	durationMs?: number | null;
	tier: ImportTier;
	pick?: SongItem | null;
	/** Empty for matched rows. */
	candidates: SongItem[];
}
export type ImportResolved =
	| { kind: 'song'; song: SongItem }
	| { kind: 'album'; id: string }
	| { kind: 'artist'; id: string }
	| { kind: 'playlist' };

export const importReadLink = (link: string) => invoke<ImportPreview>('import_read', { link });
export const importReadPath = (path: string) => invoke<ImportPreview>('import_read', { path });
/** A dropped file: the bytes go over as the raw request body (a webview drop has no path). */
export const importReadFile = async (file: File) =>
	invoke<ImportPreview>('import_read_file', new Uint8Array(await file.arrayBuffer()), {
		headers: { 'x-file-name': encodeURIComponent(file.name) }
	});
/** `lists` are indices into the last preview. */
export const importStart = (lists: number[]) => invoke<ImportSnapshot>('import_start', { lists });
export const importStatus = () => invoke<ImportSnapshot | null>('import_status');
export const importRows = (tier: ImportTier) => invoke<ImportRow[]>('import_rows', { tier });
/** `null` leaves the track out. A song picked here is remembered for every later import. */
export const importPick = (key: string, song: SongItem | null) =>
	invoke<ImportSnapshot>('import_pick', { key, song });
export const importCreate = (options: {
	names?: Record<number, string>;
	local?: boolean;
	/** Keep the lists read off a link up to date with Spotify on their own. */
	auto?: boolean;
}) => invoke<void>('import_create', { options });
/** Stops a running import, or puts away a finished one. */
export const importCancel = () => invoke<void>('import_cancel');
/** The Spotify link a playlist was imported from, and whether it updates by itself. */
export const importSource = (playlistId: string) =>
	invoke<{ url: string; auto: boolean } | null>('import_source', { playlistId });
export const importSetAuto = (playlistId: string, on: boolean) =>
	invoke<void>('import_set_auto', { playlistId, on });
export const importUpdate = (playlistId: string) =>
	invoke<ImportSnapshot>('import_update', { playlistId });
export const importResolve = (link: string) => invoke<ImportResolved>('import_resolve', { link });

// --- events (context/11). Each returns an unlisten fn; call it on component teardown. --------
export const onNowPlaying = (cb: (n: NowPlaying) => void): Promise<UnlistenFn> =>
	listen<NowPlaying>('now-playing', (e) => cb(e.payload));
/**
 * The backend asked YouTube what a track's rating really is and got a different answer than the
 * row we were handed (issue #93). Fires only on a change, at most once per track start.
 */
export const onRating = (cb: (videoId: string, rating: Rating) => void): Promise<UnlistenFn> =>
	listen<{ videoId: string; rating: Rating }>('rating', (e) =>
		cb(e.payload.videoId, e.payload.rating)
	);
/** Linux and Windows: mpv has this track's music video (or will as soon as the track starts). */
export const onVideoReady = (cb: (videoId: string) => void): Promise<UnlistenFn> =>
	listen<string>('video-ready', (e) => cb(e.payload));
export const onQueueChanged = (cb: (q: QueueState) => void): Promise<UnlistenFn> =>
	listen<QueueState>('queue-changed', (e) => cb(e.payload));
/**
 * The queue moved but its track list did not: only the play pointer and the flags changed.
 * Emitted instead of `queue-changed` on every advance and skip, because the full item list is
 * megabytes on a big playlist and a Tauri event delivers its payload as JavaScript *source*.
 * `current` carries the playing row so a metadata backfill (duration, artists) still lands.
 */
export interface QueueIndex {
	currentIndex: number;
	shuffle?: boolean;
	dynamic?: boolean;
	repeat?: RepeatMode;
	sourceName?: string | null;
	sourceId?: string | null;
	prevTrack?: string | null;
	current: SongItem | null;
	autoplay?: boolean | null;
}

export const onQueueIndex = (cb: (q: QueueIndex) => void): Promise<UnlistenFn> =>
	listen<QueueIndex>('queue-index', (e) => cb(e.payload));
/**
 * Autoplay topped the queue up at the tail. Carries only the new rows plus the resulting length, so
 * an endless radio session does not re-ship the whole list (which a Tauri event delivers as
 * JavaScript *source*) every twenty tracks. `len` is the resync guard: if the array we hold does
 * not reach that length once the rows are appended, an event was missed and the panel refetches.
 */
export interface QueueAppended {
	items: SongItem[];
	len: number;
	currentIndex: number;
}

export const onQueueAppended = (cb: (q: QueueAppended) => void): Promise<UnlistenFn> =>
	listen<QueueAppended>('queue-appended', (e) => cb(e.payload));
/** Main window shown/hidden (close-to-tray, the mini player). WebKitGTK never tells the page. */
export const onUiVisible = (cb: (v: boolean) => void): Promise<UnlistenFn> =>
	listen<boolean>('ui-visible', (e) => cb(e.payload));
/** `limusic-app <link>` (#348): the arguments a cold launch was given, handed over once... */
export const takeLaunchArgs = () => invoke<string[]>('take_launch_args');
/**
 * A window whose web process crashed or stopped responding was reloaded at Home (#807). Handed
 * over once: the main window shows it. Always null off Linux.
 */
export type WebRecovery = { reason: 'crashed' | 'unresponsive'; window: string };
export const takeWebRecovery = () => invoke<WebRecovery | null>('take_web_recovery');
/** A recovery happened while this window lived (the mini player's): take it. */
export const onWebRecovered = (cb: () => void): Promise<UnlistenFn> =>
	listen('web-recovered', () => cb());
/** ...and those of a second launch while this one runs. */
export const onOpenLink = (cb: (args: string[]) => void): Promise<UnlistenFn> =>
	listen<string[]>('open-link', (e) => cb(e.payload));
export const onPosition = (cb: (p: number) => void): Promise<UnlistenFn> =>
	listen<{ position: number }>('position', (e) => cb(e.payload.position));
export const onDuration = (cb: (d: number) => void): Promise<UnlistenFn> =>
	listen<{ duration: number }>('duration', (e) => cb(e.payload.duration));
/** Echo of every `set_volume`, so a second window's slider can't drift from what you hear. */
export const onVolume = (cb: (v: number) => void): Promise<UnlistenFn> =>
	listen<number>('volume', (e) => cb(e.payload));
export const onKaraoke = (cb: (v: boolean) => void): Promise<UnlistenFn> =>
	listen<boolean>('karaoke', (e) => cb(e.payload));
export const onKaraokeStatus = (cb: (s: KaraokeStatusEvent) => void): Promise<UnlistenFn> =>
	listen<KaraokeStatusEvent>('karaoke-status', (e) => cb(e.payload));
export const onKaraokeQueue = (cb: (e: KaraokeQueueEvent) => void): Promise<UnlistenFn> =>
	listen<KaraokeQueueEvent>('karaoke-queue', (e) => cb(e.payload));
/** The track's instrumental is (or stopped being) what plays, while the rest is still made. */
export const onKaraokeStreaming = (
	cb: (e: { videoId: string; on: boolean }) => void
): Promise<UnlistenFn> =>
	listen<{ videoId: string; on: boolean }>('karaoke-streaming', (e) => cb(e.payload));
export const onKaraokeModel = (cb: (m: KaraokeModelEvent) => void): Promise<UnlistenFn> =>
	listen<KaraokeModelEvent>('karaoke-model', (e) => cb(e.payload));
export const onPlaybackState = (cb: (s: 'playing' | 'paused') => void): Promise<UnlistenFn> =>
	listen<'playing' | 'paused'>('playback-state', (e) => cb(e.payload));
export const onPlaybackError = (cb: (msg: string) => void): Promise<UnlistenFn> =>
	listen<{ message: string }>('playback-error', (e) => cb(e.payload.message));
export const onPlaybackNotice = (cb: (msg: string) => void): Promise<UnlistenFn> =>
	listen<{ message: string }>('playback-notice', (e) => cb(e.payload.message));
/** Custom playlist artwork applied here but refused by YouTube Music (it syncs in the background,
 *  so the failure lands long after the picker closed). */
export const onCoverError = (cb: (msg: string) => void): Promise<UnlistenFn> =>
	listen<{ message: string }>('cover-error', (e) => cb(e.payload.message));
export const onImportProgress = (cb: (s: ImportSnapshot) => void): Promise<UnlistenFn> =>
	listen<ImportSnapshot>('import-progress', (e) => cb(e.payload));
export const onAuthChanged = (cb: (a: Account) => void): Promise<UnlistenFn> =>
	listen<Account>('auth-changed', (e) => cb(e.payload));
export const onAccountSelectionRequired = (cb: () => void): Promise<UnlistenFn> =>
	listen('account-selection-required', () => cb());
export interface PlaylistToggleEvent {
	playlistId: string;
	song: SongItem;
	added: boolean;
	setVideoId?: string;
}
export const onPlaylistToggled = (
	cb: (e: PlaylistToggleEvent) => void
): Promise<UnlistenFn> =>
	listen<PlaylistToggleEvent>('quick-playlist-toggled', (e) => cb(e.payload));
/**
 * Local music disappeared from disk. Fired when a play attempt finds nothing there, carrying the
 * song (and album, if that emptied it) so every view holding those ids can drop them at once.
 */
export const onLocalChanged = (cb: (removed: string[]) => void): Promise<UnlistenFn> =>
	listen<{ removed: string[] }>('local-changed', (e) => cb(e.payload.removed));
export const onLoginError = (cb: (msg: string) => void): Promise<UnlistenFn> =>
	listen<string>('login-error', (e) => cb(e.payload));
export const onLoginDone = (cb: () => void): Promise<UnlistenFn> =>
	listen('login-done', () => cb());

// --- lyrics ---------------------------------------------------------------------------------
export interface LyricWord {
	text: string;
	start_ms: number;
	end_ms: number;
	/** Background vocals, with timings of their own; drawn smaller, under the lead (`lyricvoices.ts`). */
	bg?: boolean;
}
export interface LyricLine {
	/** Start cue in milliseconds; present ⇔ the line is synced. */
	time_ms?: number;
	end_time_ms?: number;
	text: string;
	words?: LyricWord[];
	translation?: string;
	/** Latin-script reading of `text` (#202). Word-timed only when Apple Music wrote it. */
	romanized?: string;
	romanized_words?: LyricWord[];
	/** Which singer: `v1`, `v2`, ... and `v1000` for everyone together. A second singer's lines
	 *  sit on the opposite side (`lyricvoices.ts`), named by `Lyrics.singers`. */
	agent?: string;
}
/** Singers' names by the `agent` their lines carry (`{ v1: 'Lady Gaga' }`). A singer with no name
 *  has no entry. */
export type Singers = Record<string, string>;
export interface Lyrics {
	/** Attribution for the panel footer ("LRCLIB", "Source: Musixmatch", …). */
	source: string;
	/** Id of the provider that answered (`LyricsProvider.id`). */
	provider: string;
	synced: boolean;
	instrumental: boolean;
	lines: LyricLine[];
	/** The source was picked by hand for this song (or its timing nudged). */
	pinned: boolean;
	/** Timing nudge in ms, positive = lyrics later. */
	offset_ms: number;
	/** Limusic's revision of the lyric. Absent from every other source. */
	revision?: number;
	/** Who synced a community lyric on Limusic, oldest first. Absent everywhere else. */
	authors?: string[];
	/** The provider Limusic mirrored the lyric from ("Boidu"). Absent everywhere else. */
	via?: string;
	/** Limusic's names for the singers (#768): one goes above the first line of each turn.
	 *  Absent when it names nobody, and from every other source. */
	singers?: Singers;
}
// A type, not an interface: `invoke` takes a record, and only a type alias is assignable to one.
export type LyricsTrack = {
	videoId: string;
	title: string;
	artists: string;
	album?: string;
	duration?: number;
	/** Title and artist typed in the source picker, not the song's own. */
	searched?: boolean;
};
/** Cached on the Rust side, down the user's provider order. `null` = none found. `source` asks that
 *  one provider alone and caches nothing (the source picker's preview); it rejects when the
 *  provider couldn't be reached, which is not the same as it having no lyrics. */
export const getLyrics = (args: LyricsTrack & { source?: string }) =>
	invoke<Lyrics | null>('get_lyrics', args);
/** Keep `source`'s lyrics for this song, or (`null`) hand it back to the provider order. */
export const chooseLyricsSource = (args: LyricsTrack & { source: string | null }) =>
	invoke<Lyrics | null>('choose_lyrics_source', args);
export const setLyricsOffset = (videoId: string, offsetMs: number) =>
	invoke<void>('set_lyrics_offset', { videoId, offsetMs });
/** Where the lyric editor starts: the song's lyrics as their provider sent them (no romanization
 *  this app worked out), or `null` when nothing has any. */
export interface LyricsEditorStart {
	lyrics: Lyrics | null;
	/** The revision the service has live for the song: what a submission is based on. */
	base_revision: number | null;
}
export const lyricsEditorStart = (t: LyricsTrack) =>
	invoke<LyricsEditorStart>('lyrics_editor_start', {
		videoId: t.videoId,
		title: t.title,
		artists: t.artists,
		album: t.album,
		duration: t.duration
	});
/** One provider's lyrics for the editor to start from, as it sent them. `null`: it has none (an
 *  instrumental counts as none); rejects when it couldn't be reached. */
export const lyricsEditorSource = (t: LyricsTrack, source: string) =>
	invoke<Lyrics | null>('lyrics_editor_source', {
		videoId: t.videoId,
		title: t.title,
		artists: t.artists,
		album: t.album,
		duration: t.duration,
		source
	});
/** Each word's romanization, per line as the editor split it, `null` where a word needs none: the
 *  editor's hint under each word (#676), never submitted. */
export const lyricsWordReadings = (lines: string[][]) =>
	invoke<(string | null)[][]>('lyrics_word_readings', { lines });
/** `lyrics` with the romanization the player would add, timed by the words where it can be: the
 *  lyric editor's preview. */
export const lyricsRomanize = (lyrics: Lyrics) => invoke<Lyrics>('lyrics_romanize', { lyrics });
// --- Limusic Lyrics account (`limusic.rs`) ---
export interface LimusicAccount {
	/** Null while the account is anonymous: it has no public name. */
	handle: string | null;
	anonymous: boolean;
	avatar_url: string | null;
	score: number;
	joined_at: number;
	role: 'user' | 'reviewer' | 'lead' | 'admin' | '';
	trusted: boolean;
	can_review: boolean;
	/** Reviewers' notes on this account's lyrics not read yet. */
	unread_notes: number;
}
export interface LimusicAccountState {
	/** There is a session: an anonymous one counts. */
	signed_in: boolean;
	handle: string | null;
	/** The session is an anonymous account (no handle). */
	anonymous: boolean;
	/** A code (`expired`, `banned`, `failed`, `session_ended`) when a sign-in or a session ended badly. */
	error?: string | null;
}
export interface LimusicProviders {
	/** The identities that can be linked. May be empty. */
	providers: string[];
	/** The service has anonymous accounts: the gate for contributing at all. False for an older
	 *  service, a 404 or no connection. */
	anonymous: boolean;
}
export const limusicProviders = () => invoke<LimusicProviders>('limusic_providers');
export const limusicStatus = () => invoke<LimusicAccountState>('limusic_status');
/** Opens the browser; resolves with the code to compare with the confirm page. With an anonymous
 *  session the identity is linked to it, with none a linked account is made. The outcome arrives
 *  through `onLimusicAccount`. Rejects with a code (`rate_limited`, `unavailable`, ...). */
export const limusicSignIn = (provider: string) => invoke<string>('limusic_sign_in', { provider });
export const limusicCancel = () => invoke<void>('limusic_cancel');
export const limusicSignOut = () => invoke<void>('limusic_sign_out');
export const limusicMe = () => invoke<LimusicAccount | null>('limusic_me');
/** Rejects with the service's code: `taken`, `invalid`, `rate_limited`, `unauthorized`. */
export const limusicRename = (handle: string) => invoke<LimusicAccount>('limusic_rename', { handle });
/** A cached lyric was replaced behind the one on screen (a newer Limusic revision, or Limusic has
 *  the song now, or its lyric was taken down). The payload is the video id: ask again. */
export const onLyricsUpdated = (cb: (videoId: string) => void): Promise<UnlistenFn> =>
	listen<string>('lyrics-updated', (e) => cb(e.payload));
/** The lyric Limusic has live for a song: its votes, mine, and whether it is my own work. */
export interface LimusicLyricState {
	revision: number;
	up: number;
	down: number;
	my_vote: -1 | 0 | 1;
	own: boolean;
}
/** `null` when the song has no live lyric. Rejects with a code when the service can't say. */
export const limusicLyricState = (videoId: string) =>
	invoke<LimusicLyricState | null>('limusic_lyric_state', { videoId });
/** 1, -1, or 0 to take the vote back. The first one makes an anonymous account, silently.
 *  Rejects with the service's code: `own`, `not_found`, `rate_limited`, `banned`, `unavailable`. */
export const limusicVote = (videoId: string, value: -1 | 0 | 1) =>
	invoke<Pick<LimusicLyricState, 'up' | 'down' | 'my_vote'>>('limusic_vote', { videoId, value });
export type LimusicReportReason = 'wrong_song' | 'timing' | 'text' | 'abuse';
/** Rejects with the service's code, as a vote does. */
export const limusicReport = (videoId: string, reason: LimusicReportReason, note?: string) =>
	invoke<void>('limusic_report', { videoId, reason, note: note || null });
export const onLimusicAccount = (cb: (s: LimusicAccountState) => void): Promise<UnlistenFn> =>
	listen<LimusicAccountState>('limusic-account', (e) => cb(e.payload));
export interface LimusicSubmission {
	video_id: string;
	lines: LyricLine[];
	title: string;
	artist: string;
	album?: string;
	duration?: number;
	base_revision: number | null;
	/** `{}` for no names. Absent (a draft from before names) keeps the live lyric's. */
	singers?: Singers;
	/** Marks the song as having no lyrics; `lines` is empty then. */
	instrumental?: boolean;
}
export type LimusicSubmitted =
	| { kind: 'published'; revision: number }
	| { kind: 'pending'; revision: number }
	| { kind: 'failed'; code: string; detail: string | null };
export const limusicSubmit = (submission: LimusicSubmission) =>
	invoke<LimusicSubmitted>('limusic_submit', { submission });
/** The song's live revision on the service now, null when it has no live lyric. Rejects when the
 *  service can't be asked. */
export const limusicLiveRevision = (videoId: string) =>
	invoke<number | null>('limusic_live_revision', { videoId });
// Review (reviewers only). Every call rejects with the service's code: `forbidden`,
// `unauthorized`, `not_found`, `not_reviewable`, `stale`, `rate_limited`, `unavailable`.
export interface LimusicQueueItem {
	revision: number;
	video_id: string;
	title: string;
	artist: string;
	duration: number | null;
	/** Null when the sender is anonymous. */
	author: string | null;
	/** `new`, `edit`, or `reported` (a live lyric with enough open reports). */
	kind: string;
	created_at: number;
	reports: number;
	/** Another reviewer who has it open. */
	reviewing?: string | null;
}
export interface LimusicQueue {
	items: LimusicQueueItem[];
	/** Pass as `after` for the next page, null on the last. */
	next: number | null;
}
export interface LimusicRevision {
	revision: number;
	video_id: string;
	status: string;
	kind: string;
	author: string | null;
	title: string;
	artist: string;
	album: string | null;
	duration: number | null;
	base_revision: number | null;
	note: string | null;
	created_at: number;
	/** The submitted lines, ready for `LyricsView`'s `preview`. */
	lyrics: Lyrics | null;
	/** It marks the song as having no lyrics (`lyrics` is null then). */
	instrumental: boolean;
	/** The author's revisions that went live, and those a reviewer rejected. Absent for mirrored ones. */
	author_record: { approved: number; rejected: number } | null;
}
/** Oldest first, 50 a page. */
export const limusicReviewQueue = (after?: number) =>
	invoke<LimusicQueue>('limusic_review_queue', { after: after ?? null });
/** Mark the submission this reviewer has open, null to let go. Resolves with another reviewer who
 *  has it already (this one then holds nothing), else null. */
export const limusicReviewClaim = (revision: number | null) =>
	invoke<{ by: string; since: number } | null>('limusic_review_claim', { revision });
export const limusicReviewRevision = (revision: number) =>
	invoke<LimusicRevision>('limusic_review_revision', { revision });
/** The song's live community lyric from the service itself (never a lyrics provider), or null. */
export const limusicLiveLyrics = (videoId: string) =>
	invoke<Lyrics | null>('limusic_live_lyrics', { videoId });
/** Resolves with the service's status: `published`, `rejected`, or `reverted` (a live lyric taken
 *  down). An approval also replaces the song's cached lyric here. */
export const limusicReview = (
	revision: number,
	videoId: string,
	verdict: 'approve' | 'reject',
	reason?: string,
	/** With an approval of a pending revision: the reviewer's fix, live in place of what was sent. */
	lines?: LyricLine[],
	/** The fix's names, with `lines` only. Absent keeps the author's. */
	singers?: Singers
) =>
	invoke<string>('limusic_review', {
		revision,
		videoId,
		verdict,
		reason: reason ?? null,
		lines: lines ?? null,
		singers: singers ?? null
	});
/** A reviewer turned down my latest version of a song, and nothing went live after it. */
export interface LimusicRejection {
	/** That version, which `limusicReviewRevision` still returns to its author. */
	revision: number;
	reason: string | null;
	at: number | null;
}
export const limusicMyRejection = (videoId: string) =>
	invoke<LimusicRejection | null>('limusic_my_rejection', { videoId });

// Lyric editor drafts: one file per song, the same files the native app reads, so a draft started
// in either app opens in the other. Before that they lived in localStorage under
// `lyrics_draft:<id>`; the first draft call moves those to files, the newer copy winning.
const OLD_DRAFT_PREFIX = 'lyrics_draft:';
let draftQueue: Promise<unknown> | null = null;
/** Runs after every draft call before it, so a save never lands after the delete that follows. */
function draftCall<T>(f: () => Promise<T>): Promise<T> {
	draftQueue ??= moveOldDrafts();
	const p = draftQueue.then(f);
	draftQueue = p.catch(() => {});
	return p;
}
async function moveOldDrafts() {
	const savedAt = (raw: string | null) => {
		try {
			return Number(JSON.parse(raw ?? '').savedAt) || 0;
		} catch {
			return -1;
		}
	};
	let keys: string[] = [];
	try {
		keys = Object.keys(localStorage).filter((k) => k.startsWith(OLD_DRAFT_PREFIX));
	} catch {
		return;
	}
	for (const key of keys) {
		const videoId = key.slice(OLD_DRAFT_PREFIX.length);
		try {
			const old = localStorage.getItem(key);
			const file = await invoke<string | null>('lyric_draft_read', { videoId });
			if (old && (file === null || savedAt(old) > savedAt(file)))
				await invoke('lyric_draft_write', { videoId, json: old });
			localStorage.removeItem(key);
		} catch {
			// Not a video id, or the disk refused: left where it is for the next launch.
		}
	}
}
export const lyricDraftRead = (videoId: string) =>
	draftCall(() => invoke<string | null>('lyric_draft_read', { videoId }));
/** `null` deletes the draft, and a copy the move left in localStorage, which would come back. */
export const lyricDraftWrite = (videoId: string, json: string | null) =>
	draftCall(async () => {
		if (json === null) localStorage.removeItem(OLD_DRAFT_PREFIX + videoId);
		await invoke<void>('lyric_draft_write', { videoId, json });
	});
/** Every stored draft as `[videoId, json]`, unchecked. */
export const lyricDrafts = () => draftCall(() => invoke<[string, string][]>('lyric_drafts'));
/** The move alone, at startup and before Try the new Limusic: after the switch this app may never
 *  show its window again, and the native app cannot read localStorage. */
export const moveLyricDrafts = () => draftCall(async () => {});
/** One linked account on the lyrics team page (admins only). */
export interface LimusicMember {
	handle: string;
	avatar_url: string | null;
	role: 'user' | 'reviewer' | 'lead' | 'admin';
	banned: boolean;
	score: number;
	approved: number;
	rejected: number;
	joined_at: number;
	/** This is the admin looking: no controls on it. */
	you: boolean;
	/** How this account reviews. Null from an older service. */
	reviews: LimusicReviewStats | null;
}
export interface LimusicReviewStats {
	total: number;
	approved: number;
	fixed: number;
	rejected: number;
	taken_down: number;
	/** Its approvals that were taken down since. */
	overturned: number;
	last_30_days: number;
	last_at: number | null;
}
/** What a reviewer decided about my lyrics, never who. */
export interface LimusicNote {
	id: number;
	revision: number;
	video_id: string;
	title: string;
	artist: string;
	verdict: 'approve' | 'reject' | 'takedown';
	fixed: boolean;
	reason: string | null;
	at: number;
	unread: boolean;
}
export const limusicNotes = () => invoke<LimusicNote[]>('limusic_notes');
export const limusicNotesSeen = (last: number) => invoke<void>('limusic_notes_seen', { last });
/** Staff then contributors with points for an empty `q`, else the handles holding it. */
export const limusicAdminAccounts = (q: string) => invoke<LimusicMember[]>('limusic_admin_accounts', { q });
export const limusicAdminUpdate = (handle: string, change: { role?: LimusicMember['role']; banned?: boolean }) =>
	invoke<LimusicMember>('limusic_admin_update', { handle, role: change.role ?? null, banned: change.banned ?? null });
/** Puts an earlier revision of the song back, or `null` for no lyric. Resolves with the live one. */
export const limusicRevert = (videoId: string, toRevision: number | null, reason?: string) =>
	invoke<number | null>('limusic_revert', { videoId, toRevision, reason: reason ?? null });
/** A pasted or picked lyric file (TTML, eLRC, LRC) as lines, by the parsers the providers use.
 *  Empty for plain text. Rejects with `too_large` over 1 MB. */
export const lyricsParse = (text: string) => invoke<LyricLine[]>('lyrics_parse', { text });
/** Word-synced lines as an Enhanced LRC file, through a save dialog that offers
 *  "Artist - Title.lrc". `false` when the dialog was cancelled and nothing was written. */
export const saveSyncedLyrics = (title: string, artists: string, lines: LyricLine[]) =>
	invoke<boolean>('save_synced_lyrics', { title, artists, lines });
/** A position read from the player this instant and the wall-clock time (Unix ms) of the read:
 *  what the lyric editor places a tap with (`stampTap`). `null` with nothing loaded. */
export interface PlaybackClock {
	position: number;
	atMs: number;
	speed: number;
	paused: boolean;
}
export const playbackClock = () => invoke<PlaybackClock | null>('playback_clock');
export interface LyricsProvider {
	id: string;
	name: string;
	on: boolean;
}
/** Every provider in the user's order (setting `lyrics_providers`: ids, `-id` switched off). */
export const lyricsProviders = () => invoke<LyricsProvider[]>('lyrics_providers');

// --- Window ------------------------------------------------------------------------------------
/** Theater mode's fullscreen. Not `getCurrentWindow().setFullscreen` (#139): Windows needs the
 *  maximized state undone first and the frame recalculated after, in that order, on the main
 *  thread. Rust also puts the maximized state back when theater closes. */
export const theaterFullscreen = (on: boolean) => invoke<void>('theater_fullscreen', { on });

// --- Last.fm scrobbling ---------------------------------------------------------------------
export interface LastfmState {
	connected: boolean;
	username?: string | null;
	/** Set when a connect attempt failed (timeout, network, rejected) — show it as a toast. */
	error?: string | null;
}
export const lastfmStatus = () => invoke<LastfmState>('lastfm_status');
/** Opens the browser auth flow; the outcome arrives via onLastfmState, not this promise. */
export const lastfmConnect = () => invoke<void>('lastfm_connect');
/** Also cancels an in-flight connect (the auth poll checks and bails). */
export const lastfmDisconnect = () => invoke<void>('lastfm_disconnect');
export const onLastfmState = (cb: (s: LastfmState) => void): Promise<UnlistenFn> =>
	listen<LastfmState>('lastfm-state', (e) => cb(e.payload));
/** `Profile` in lastfm.rs. Counts are 0 when Last.fm left them out. */
export interface LastfmProfile {
	image: string | null;
	url: string | null;
	scrobbles: number;
	artists: number;
	tracks: number;
	/** Epoch seconds the account was created. */
	since: number;
}
/** `null` when not connected or Last.fm didn't answer. */
export const lastfmProfile = () => invoke<LastfmProfile | null>('lastfm_profile');
/** The track fields the scrobbler reads. A `SongItem` is one. */
export interface ScrobbleTrack {
	video_id: string;
	title: string;
	artists: string;
	album?: string | null;
	is_video?: boolean;
	/** Tells `resolve` which word YouTube joined the artists with in this language (#439). */
	artist_runs?: ArtistRun[];
}
/** `Resolved` in lastfm.rs: what a track scrobbles as, and which settings made it so. */
export interface ScrobblePreview {
	artist: string;
	title: string;
	album: string;
	skip: 'edit' | 'incomplete' | null;
	edit: number | null;
	split: boolean;
	rules: number[];
	errors: [number, string][];
}
/** `config` is the Scrobbling tab's state as JSON, saved or not. */
export const lastfmPreview = (config: string, track: ScrobbleTrack) =>
	invoke<ScrobblePreview>('lastfm_preview', { config, track });

// --- ListenBrainz scrobbling ----------------------------------------------------------------
// Same `ScrobbleTrack`/`ScrobblePreview` shapes as Last.fm: both services send what `resolve`
// in lastfm.rs computes. Only the account calls differ.
export interface ListenBrainzState {
	connected: boolean;
	username?: string | null;
	error?: string | null;
}
export const listenbrainzStatus = () => invoke<ListenBrainzState>('listenbrainz_status');
/** Validates the pasted user token and stores it. Rejects on a bad token or no network. */
export const listenbrainzConnect = (token: string, url?: string) =>
	invoke<void>('listenbrainz_connect', { token, url });
export const listenbrainzDisconnect = () => invoke<void>('listenbrainz_disconnect');
export const onListenBrainzState = (cb: (s: ListenBrainzState) => void): Promise<UnlistenFn> =>
	listen<ListenBrainzState>('listenbrainz-state', (e) => cb(e.payload));
/** Why ListenBrainz refuses listens (`problem` in listenbrainz.rs): `email` until the MetaBrainz
 *  email is verified, `rejected` for a token it no longer takes. `null` once one goes through. */
export type ListenBrainzProblem = 'email' | 'rejected';
export const onListenBrainzProblem = (
	cb: (p: ListenBrainzProblem | null) => void
): Promise<UnlistenFn> =>
	listen<ListenBrainzProblem | null>('listenbrainz-problem', (e) => cb(e.payload));
/** `Profile` in listenbrainz.rs. */
export interface ListenBrainzProfile {
	username: string;
	url: string;
	listens: number;
}
/** `null` when not connected or ListenBrainz didn't answer. */
export const listenbrainzProfile = () => invoke<ListenBrainzProfile | null>('listenbrainz_profile');

// --- Listen Together (context/19) -----------------------------------------------------------
export interface LtUser {
	user_id: string;
	username: string;
	is_host: boolean;
	is_connected: boolean;
}
export interface LtTrack {
	id: string;
	title: string;
	artist: string;
	thumbnail?: string | null;
	duration_ms: number;
	/** Name of the guest who added this track to the session queue. */
	queued_by?: string | null;
}
export interface LtPendingJoin {
	userId: string;
	username: string;
}
export interface LtSuggestion {
	id: string;
	from_user_id: string;
	from_username: string;
	track: LtTrack;
}
export interface LtState {
	status: 'disconnected' | 'connecting' | 'connected';
	role: 'none' | 'host' | 'guest';
	/** Asked to create/join and awaiting the room (host approval) — show a waiting state. */
	requesting: boolean;
	roomCode: string | null;
	myId: string | null;
	/** Empty means the built-in default; the backend resolves it when it connects. */
	serverUrl: string;
	/** What that default is. Only ever rendered inside the "change server" panel. */
	defaultServerUrl: string;
	/** Host: join requests are approved without asking. A saved preference. */
	autoAdmit: boolean;
	/** Host: guests may play, pause, skip, seek and edit the queue. A saved preference. */
	allowGuests: boolean;
	/** The room's host lets guests control it: a guest's controls and queue edits go to the host. */
	guestControl: boolean;
	users: LtUser[];
	currentTrack: LtTrack | null;
	queue: LtTrack[];
	pendingJoins: LtPendingJoin[];
	suggestions: LtSuggestion[];
}

export const ltGetState = () => invoke<LtState>('lt_get_state');
export const ltSetServerUrl = (url: string) => invoke<void>('lt_set_server_url', { url });
export const ltSetAutoAdmit = (on: boolean) => invoke<void>('lt_set_auto_admit', { on });
export const ltSetAllowGuests = (on: boolean) => invoke<void>('lt_set_allow_guests', { on });
export const ltCreateRoom = (username: string) => invoke<void>('lt_create_room', { username });
export const ltJoinRoom = (code: string, username: string) =>
	invoke<void>('lt_join_room', { code, username });
export const ltLeave = () => invoke<void>('lt_leave');
export const ltApproveJoin = (userId: string) => invoke<void>('lt_approve_join', { userId });
export const ltRejectJoin = (userId: string) => invoke<void>('lt_reject_join', { userId });
export const ltKick = (userId: string) => invoke<void>('lt_kick', { userId });
export const ltTransferHost = (userId: string) => invoke<void>('lt_transfer_host', { userId });
export const ltApproveSuggestion = (id: string) => invoke<void>('lt_approve_suggestion', { id });
export const ltRejectSuggestion = (id: string) => invoke<void>('lt_reject_suggestion', { id });
export const ltRequestSync = () => invoke<void>('lt_request_sync');

export const onLtState = (cb: (s: LtState) => void): Promise<UnlistenFn> =>
	listen<LtState>('lt-state', (e) => cb(e.payload));
export const onLtNotice = (cb: (msg: string) => void): Promise<UnlistenFn> =>
	listen<string>('lt-notice', (e) => cb(e.payload));
/** Host with auto-admit on: someone came in without a click. Payload is their name. */
export const onLtJoined = (cb: (username: string) => void): Promise<UnlistenFn> =>
	listen<string>('lt-joined', (e) => cb(e.payload));

// Device link: the phone as a remote, and Continue here (src-tauri/src/devicelink.rs).
export interface LinkDevice {
	id: string;
	name: string;
	online: boolean;
	playing: boolean;
	/** History and searches shared with it; null until the user answered. */
	share: boolean | null;
	/** Its last hello said it shares history back; null until it said hello. */
	theyShare: boolean | null;
}
export interface LinkState {
	/** `off`: no link. `unsupported`: a server of the user's own predates linking and never
	 *  answered. `unreachable`: no code came back in time, the network is in the way. */
	status: 'off' | 'connecting' | 'connected' | 'unsupported' | 'unreachable';
	error: string | null;
	/** The server the link was made on; empty means the default. */
	server: string;
	/** This desktop's name as the other devices see it. */
	selfName: string;
	/** A live pairing code; `expiresAt` is unix ms on this machine's clock. */
	pairing: { code: string; expiresAt: number } | null;
	/** The other linked devices. */
	devices: LinkDevice[];
	/** Another device that is playing, or played last. */
	player: { id: string; name: string; online: boolean } | null;
	track: LtTrack | null;
	isPlaying: boolean;
	/** The player bar shows and controls the player's playback, not this desktop's. */
	remote: boolean;
	/** A device waiting on "share history and searches with it?". */
	prompt: { id: string; name: string } | null;
	/** Appearance's "Match my other devices". */
	matchTheme: boolean;
}

export const linkState = () => invoke<LinkState>('link_state');
export const linkStartPairing = () => invoke<void>('link_start_pairing');
export const linkCancelPairing = () => invoke<void>('link_cancel_pairing');
export const linkUnlink = (deviceId: string) => invoke<void>('link_unlink', { deviceId });
export const linkForget = () => invoke<void>('link_forget');
export const linkContinueHere = () => invoke<void>('link_continue_here');
/** The device picker: play on `deviceId`, or on this desktop when it is empty. */
export const linkPlayOn = (deviceId: string) => invoke<void>('link_play_on', { deviceId });
export const onLinkState = (cb: (s: LinkState) => void): Promise<UnlistenFn> =>
	listen<LinkState>('link-state', (e) => cb(e.payload));

// Ecosystem sync (src-tauri/src/devicelink/sync.rs): the webview owns searches and the look, so
// it pushes them on every change and applies what a linked device sends.
export const linkSetSharing = (deviceId: string, on: boolean) =>
	invoke<void>('link_set_sharing', { deviceId, on });
export const linkSetMatchTheme = (on: boolean) => invoke<void>('link_set_match_theme', { on });
export const linkSyncSearches = (searches: SearchState) =>
	invoke<void>('link_sync_searches', { searches });
/** The look as linked devices share it (`sync_theme` without `kind` and `at_ms`). */
export interface LinkLook {
	theme: string;
	accent: string | null;
	hue: number | null;
	radius_px: number | null;
	font_body: string | null;
	font_heading: string | null;
}
export const linkSyncLook = (look: LinkLook, user: boolean) =>
	invoke<void>('link_sync_look', { look, user });
export const onLinkSyncSearches = (cb: (s: Partial<SearchState>) => void): Promise<UnlistenFn> =>
	listen<Partial<SearchState>>('link-sync-searches', (e) => cb(e.payload));
export const onLinkSyncTheme = (cb: (l: Partial<LinkLook>) => void): Promise<UnlistenFn> =>
	listen<Partial<LinkLook>>('link-sync-theme', (e) => cb(e.payload));

export const getMatugenTheme = () => invoke<string | null>('get_matugen_theme');
export const onMatugenThemeChanged = (cb: (css: string | null) => void): Promise<UnlistenFn> =>
	listen<string | null>('matugen-theme-changed', (event) => cb(event.payload));
export const startMatugenWatcher = () => invoke<void>('start_matugen_watcher');
export const stopMatugenWatcher = () => invoke<void>('stop_matugen_watcher');

/** A Cast device on the network (src-tauri/src/castout.rs). */
export interface CastDevice {
	id: string;
	name: string;
	model?: string | null;
	kind: 'speaker' | 'tv' | 'group';
}
/** What is casting, and what is being connected to. */
export interface CastState {
	device: CastDevice | null;
	connecting: string | null;
}
/** A cast message: `key` is translated as `cast.<key>`. */
export interface CastNotice {
	key: string;
	name?: string | null;
	title?: string | null;
	count?: number | null;
}

/** The device picker opened or closed: discovery runs while it is open. Answers the devices
 *  already found. */
export const castPicker = (open: boolean) => invoke<CastDevice[]>('cast_picker', { open });
/** Play on a device. Rejects with a key (`cast.<key>`) when it can't. */
export const castStart = (id: string) => invoke<void>('cast_start', { id });
export const castStop = () => invoke<void>('cast_stop');
export const castState = () => invoke<CastState>('cast_state');
export const onCastDevices = (cb: (devices: CastDevice[]) => void): Promise<UnlistenFn> =>
	listen<CastDevice[]>('cast-devices', (e) => cb(e.payload));
export const onCastState = (cb: (state: CastState) => void): Promise<UnlistenFn> =>
	listen<CastState>('cast-state', (e) => cb(e.payload));
export const onCastNotice = (cb: (notice: CastNotice) => void): Promise<UnlistenFn> =>
	listen<CastNotice>('cast-notice', (e) => cb(e.payload));

/** How much one section of a backup file holds. */
export interface BackupCounts {
	settings: number;
	web: number;
	playlists: number;
	playlist_tracks: number;
	plays: number;
	songs: number;
	connections: number;
	credentials: number;
	accounts: number;
}

/** What a backup file holds, or what one would hold right now. */
export interface BackupManifest {
	app_version: string;
	exported_at: number;
	version: number;
	/** The sections present, in the dialog's order: `settings`, `playlists`, `history`,
	 *  `connections`, `credentials`. */
	present: string[];
	counts: BackupCounts;
}

/** The webview preferences to write back after a restore, `null` unless Settings was in it. */
export interface BackupRestored {
	web: Record<string, string> | null;
	counts: BackupCounts;
}

/** Write the ticked sections to a file the person picks. `false` when they cancelled the dialog.
 *  `filter` names the file type in that dialog, so it is the caller's to word in its own language. */
export const backupExport = (kinds: string[], web: string, name: string, filter: string) =>
	invoke<boolean>('backup_export', { kinds, web, name, filter });
/** What the export picker offers: every section with the count it would carry right now. */
export const backupLive = (web: string) => invoke<BackupManifest>('backup_live', { web });
/** What a chosen file holds, without writing anything. */
export const backupManifest = (path: string) => invoke<BackupManifest>('backup_manifest', { path });
/** Put the ticked sections back. */
export const backupRestore = (path: string, kinds: string[]) =>
	invoke<BackupRestored>('backup_restore', { path, kinds });

export interface AutomaticBackupSchedule {
	enabled: boolean;
	folder: string;
	intervalHours: number;
}

export interface AutomaticBackupStatus {
	schedule: AutomaticBackupSchedule;
	lastSuccess: number | null;
	error: string | null;
	pausedForRestore: boolean;
	retainedBackups: number;
}

export const autoBackupStatus = () => invoke<AutomaticBackupStatus>('auto_backup_status');
export const setAutoBackup = (schedule: AutomaticBackupSchedule) =>
	invoke<void>('set_auto_backup', { schedule });
export const syncAutoBackupWebPrefs = (web: Record<string, string>, restored: boolean) =>
	invoke<void>('sync_auto_backup_web_prefs', { web, restored });
