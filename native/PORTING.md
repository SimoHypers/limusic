# Native Rust interface

Stage 1 of replacing the Svelte/TypeScript interface. **Never compiled or run.**
The Tauri app in the parent folder is untouched and is still the full application.

Build: `./build.sh` (Linux, macOS) or `.\build.ps1 -MpvDir ...` (Windows).

## In stage 1

Song search, play, queue (add, remove, jump), previous/next, auto-advance, play/pause (and Space),
seek, volume, loudness normalisation. No webview, no Node.

Reused unchanged: `crates/innertube`, `crates/player`. `src/proxy.rs` is derived from
`src-tauri/src/audioproxy.rs`.

## Limitations

- Signed out only, one stream client (VISIONOS). Tracks it refuses will not play.
- No gapless transition: each track is resolved after the previous one ends.
- Default egui fonts: Chinese, Japanese, Korean and several other scripts show as boxes.
- No proxy setting, saved state, artwork, media keys or tray. Live streams are refused.

## Not ported

| Stage | Features | Where the logic is now |
| --- | --- | --- |
| 2 Playback parity | Gapless, crossfade, shuffle, repeat, radio, restored queue, settings, system fonts | `state.rs`, `db.rs` |
| 3 Resolving | Full client fallback, URL cache, PoToken, cipher (needs a JavaScript engine in place of the webview) | `orchestrator.rs`, `potoken/`, `cipher/` |
| 4 Accounts and browsing | Sign-in (Google login needs a browser; cookie paste does not), home, library, playlists, albums, artists, history, comments, artwork | `session.rs`, `commands.rs`, `ui/src/routes` |
| 5 Desktop | Media keys, tray, notifications, hotkeys, mini player, updater | `media.rs`, `tray.rs`, `mini.rs` |
| 6 Features | Lyrics and editor, romanisation, karaoke, downloads, local files, Spotify import, Last.fm, ListenBrainz, Discord, Listen Together, device link | matching `src-tauri/src` files |
| 7 Look | Themes, theater mode, music video, stats, translations | `ui/src` |

Most Rust logic in `src-tauri` is tied to Tauri handles and events, so each stage means separating
it from those before the new interface can call it.
