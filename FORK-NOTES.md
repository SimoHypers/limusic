# Low-memory fork of Limusic

Base: SimoHypers/limusic 1.5.0-rc.3, commit 843dda1. GPL-3.0-or-later, as upstream.

**Status: not compiled and not measured.** Expect to fix a compile error if one shows up.

## Changes

| Change | File | Platforms | Cost |
| --- | --- | --- | --- |
| glibc limited to 2 arenas, fixed 512 KiB mmap threshold | `src-tauri/src/lib.rs` | Linux | Some allocator contention under load |
| Heap trim every 60 s (was 180 s) | `src-tauri/src/lib.rs` | Linux | A little more periodic CPU |
| At most 4 async worker threads (was one per core) | `src-tauri/src/lib.rs` | All | Less parallelism for async work on 5+ cores |
| mpv built-in scripts off | `crates/player/src/lib.rs` | All | None expected: the app does not forward input to mpv |
| Expired browse-page cache entries dropped on write | `ui/src/lib/pagecache.ts` | All | None: they were never served |
| Fat LTO | `Cargo.toml` | All | Slower, hungrier build. Memory effect likely marginal |

## Deliberately unchanged

- mpv seek cache limits (64 MiB each way): lowering them weakens offline seeking in long mixes.
- 10 minute idle teardown of the BotGuard runtime and cipher webview: shorter delays playback.
- Mini player as a second webview: reusing the main one loses the instant restore.

## Compare against upstream

Build both, play the same queue for 10+ minutes, run `./measure.sh` (Linux) on each, repeat a few
times. If seeking, karaoke or scrolling feels worse, try `MALLOC_ARENA_MAX=8 ./build.sh`.

## Build differences from official releases

- Last.fm needs your own keys in `src-tauri/lastfm.keys` (see README).
- The updater still points at upstream. Accepting an update replaces this fork.
- Uses the same data folder as the official app, so your library and sign-in carry over. Don't run
  both at once.
