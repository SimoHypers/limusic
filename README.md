<div align="center">

<img src="./assets/docs/limusic-github-image.png" alt="Limusic Banner" width="100%">

# Limusic

**A native desktop YouTube Music client. Rust + Tauri, ad-free, no Electron.**

<p align="center">
  <a href="https://github.com/Mjhenning/limusic/releases/latest"><img alt="GitHub Downloads" src="https://img.shields.io/github/downloads/Mjhenning/limusic/total?style=for-the-badge&label=DOWNLOADS&color=a4c400"></a>
  <a href="https://github.com/Mjhenning/limusic/releases/latest"><img alt="GitHub Release" src="https://img.shields.io/github/v/release/Mjhenning/limusic?display_name=release&style=for-the-badge&color=a10935"></a>
  <img alt="License" src="https://img.shields.io/github/license/SimoHypers/limusic?style=for-the-badge&color=1881cc">
  <a href="https://hosted.weblate.org/engage/limusic/"><img alt="Translation status" src="https://img.shields.io/weblate/progress/limusic?server=https%3A%2F%2Fhosted.weblate.org&style=for-the-badge&label=TRANSLATED&color=6a3fb5"></a>
  <a href="https://limusic.app"><img alt="Website" src="https://img.shields.io/badge/WEBSITE-limusic-e5486e?style=for-the-badge"></a>
  <a href="https://discord.gg/jWWydPV3FF"><img alt="Discord" src="https://img.shields.io/badge/DISCORD-join-5865F2?style=for-the-badge&logo=discord&logoColor=white"></a>
  <a href="https://ko-fi.com/simohypers"><img alt="Support on Ko-fi" src="https://img.shields.io/badge/KO--FI-support-ff5e5b?style=for-the-badge&logo=kofi&logoColor=white"></a>
  <br>
  <img alt="Linux" src="https://img.shields.io/badge/Linux-FCC624?style=for-the-badge&logo=linux&logoColor=black">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-0078D6?style=for-the-badge&logoColor=white">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-000000?style=for-the-badge&logo=apple&logoColor=white">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri_2-24C8D8?style=for-the-badge&logo=tauri&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white">
</p>

**Limusic** talks directly to YouTube's internal API and plays audio through libmpv: no bundled
browser runtime, no backend server, no ads in the audio. It started as a desktop rebuild of the
playback engine behind [Metrolist](https://github.com/mostafaalagamy/Metrolist), an Android
YouTube Music client, and grew from there.

> **This is a fork.** It is based on upstream v1.4.1 and adds a local Control
> API, a single Integrations settings area, titlebar integration toggles,
> upstream-signed self-updates, and an opt-in shared-control mode for Listen
> Together sessions between capable clients. It is not published by the upstream
> project; signed releases come from [SimoHypers/limusic](https://github.com/SimoHypers/limusic),
> and unsigned QA artifacts are built on demand in [Mjhenning/limusic](https://github.com/Mjhenning/limusic).

</div>

---

## Community

Help, ideas, bug hunting and the first word on new versions and betas all happen on the Limusic
Discord.

<a href="https://discord.gg/jWWydPV3FF"><img alt="Join the Discord" src="https://img.shields.io/badge/Join_the_Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" height="40"></a>

---

## Features

<table>
<tr>
<td width="50%" valign="top">

**Listening**

- Ad-free, straight from YouTube's API
- Gapless, with loudness normalization
- Radio and automix keep the queue going
- Music videos, live radio and podcasts
- Tempo, pitch and reverb, with presets
- Your own local files too

</td>
<td width="50%" valign="top">

**Lyrics**

- Synced, word by word where the source has it
- Duets, background vocals and translations
- Nine sources, in the order you choose
- [Limusic Lyrics](https://limusic.app/lyrics/): sync a song yourself in the editor
- Karaoke takes the vocals out, on your computer

</td>
</tr>
<tr>
<td valign="top">

**Your library**

- Sign in, with several accounts at once
- Playlists, likes, saved albums and artists, uploads
- Create, edit and reorder playlists
- History in YouTube Music's own day buckets
- Listening stats, counted on your device
- Search that previews as you type

</td>
<td valign="top">

**Together**

- Listen Together rooms with friends, with opt-in shared control between capable clients
- Link [Limusic for Android](https://github.com/SimoHypers/limusic-android) and move the music between them
- Last.fm and ListenBrainz scrobbling
- Discord Rich Presence

</td>
</tr>
<tr>
<td valign="top">

**On your desktop**

- Mini player and fullscreen theater mode
- Tray icon, optional start on login
- Media keys and now playing on every OS
- `Ctrl+K` to search, `Ctrl+H` for every shortcut
- Self-updating builds

</td>
<td valign="top">

**Make it yours**

- Accent palettes, custom colors and fonts
- Adaptive colors from the playing cover
- Material You, or your wallpaper's colors through Matugen, wallust or pywal
- A custom app icon
- Nineteen languages, more on [Weblate](https://hosted.weblate.org/projects/limusic/)

</td>
</tr>
</table>

---

## Screenshots

<table>
  <tr>
    <td><img src="website/src/assets/screen-playlist.webp" alt="A playlist in Limusic"></td>
    <td><img src="website/src/assets/screen-lyrics.webp" alt="Word-by-word synced lyrics"></td>
  </tr>
  <tr>
    <td><img src="website/src/assets/screen-album.webp" alt="An album page, colors adapted to the cover"></td>
    <td><img src="website/src/assets/screen-video.webp" alt="A music video playing with lyrics alongside"></td>
  </tr>
</table>

---

<h2 align="center">Download & Install</h2>

<p align="center">
  <a href="https://github.com/SimoHypers/limusic/releases/latest">
    <img src="https://img.shields.io/badge/GitHub_Releases-100000?style=for-the-badge&logo=github&logoColor=white" height="40">
  </a>
</p>

| Platform | File | Notes |
|---|---|---|
| Windows | NSIS `-setup.exe` | Self-updating |
| Linux x86_64 | `.AppImage` | Self-updating, libmpv bundled. Needs glibc 2.36+ (Debian 12+, Ubuntu 24.04+, Fedora 37+) |
| macOS 15+ (Apple Silicon) | `.dmg` | Self-updating. Unsigned, so the first launch needs `xattr -dr com.apple.quarantine /Applications/limusic.app` |
| macOS (Intel) | none | Build from source, see [docs/BUILD-PLATFORMS.md](docs/BUILD-PLATFORMS.md) |

Only the three self-updating formats above are published here. There are no
`.msi`, `.deb`, or `.rpm` builds, and the community AUR/COPR/OBS packages track
upstream Limusic rather than this fork.

Developers can dispatch `.github/workflows/windows-fork-build.yml` for an
unsigned Windows NSIS QA artifact. It needs no signing secret and is not a
release build.

---

## Integrations and Control API

**Settings ▸ Integrations** is the single home for Discord Rich Presence, the
Control API, and OBS/Tuna output. The titlebar Integrations menu toggles the
same flags without opening Settings.

The Control API is a local, token-protected HTTP and WebSocket API for scripts,
bots, and dashboards. It is off by default, accepts the token only in a bearer
header, and exposes no CORS headers. Its full contract is in
[docs/CONTROL-API.md](docs/CONTROL-API.md).

The OBS/Tuna integration pushes the current track to a Tuna browser source. It
is a client only: Limusic does not open or control OBS.

---

---

## Scrobbling & Discord

Last.fm lives in the title bar, next to the window controls, and ListenBrainz connects from
Settings ▸ Scrobbling. Both get the same cleaned-up track (the tab's preview shows what each
play counts as). Discord is toggled from the titlebar Integrations menu or from
Settings ▸ Integrations, next to the Control API and OBS/Tuna switches.

- **Last.fm**: click the Last.fm mark, approve Limusic in the browser tab that
  opens, and you're connected for good. Tracks scrobble at the halfway point (or
  four minutes, whichever comes first), which is Last.fm's own rule. Click again
  to see the account or disconnect.
- **ListenBrainz**: open the Scrobbling settings, paste the user token from
  [listenbrainz.org/settings](https://listenbrainz.org/settings/) and connect.
  Plays submit as `playing_now` on start and one `single` listen at the same
  halfway-or-four-minutes point. A new MetaBrainz account has to verify its email first, or
  ListenBrainz turns every listen away (the Scrobbling tab says so).
- **Discord**: toggle it in the Integrations menu or settings. Green dot means
  it's live. The card shows the track, artist, album art, and a progress bar, and
  it disappears when you pause.

Building from source? Last.fm needs your own API credentials, and they are not in
the repo. Get a key at [last.fm/api/account/create](https://www.last.fm/api/account/create)
and put it in `src-tauri/lastfm.keys`:

```
LIMUSIC_LASTFM_API_KEY=your_key
LIMUSIC_LASTFM_API_SECRET=your_secret
```

Without that file everything else still builds and runs; the Last.fm button just
reports that it isn't configured.

---

## Lyrics

Open the panel with the microphone button in the player bar, next to the queue
button. It takes the same side of the window as the queue, so opening one closes
the other.

Nine sources are asked in order: [Limusic Lyrics](https://limusic.app/lyrics/), [Boidu](https://boidu.dev),
Unison, LyricsPlus, [LRCLIB](https://lrclib.net), YouTube Music's own lyrics,
then Netease, QQ Music and Kugou. Synced lyrics from any of them beat plain
text from one higher up, and plain text is the fallback when nobody has a
synced version. Matching is keyed on the track's exact length, because popular
songs exist as several cuts and the wrong one drifts a few seconds out. Results
are cached locally, so replaying a track is instant.

The first four have per-word timings, which is what lets a line highlight word
by word as it's sung. Reorder the sources or switch any of them off in
**Settings ▸ Playback ▸ Lyrics sources**, and turn on **Prefer word-by-word
lyrics** there to have word timings win over line timings from a source above.
To pick another source for one song, click the source name under the lyrics.
Netease additionally supplies translations, shown under each line where it has
them.

Note that YouTube Music's lyrics are licensed per region and are missing
entirely in some countries. Where that's the case, the other sources do all the
work.

### Limusic Lyrics and the lyric editor

[Limusic Lyrics](https://limusic.app/lyrics/) is the project's own lyrics service, filed by video, so a lyric
is timed to the exact upload you're playing. It is filled by the people who use
the app.

To add a song, click the source name under its lyrics and pick **Sync these
lyrics**, or use **Settings ▸ Contributing ▸ Open the lyric editor**. Start from
the lyrics another source already found, paste the text (pasted LRC or TTML
keeps its timings), or open a TTML or LRC file. Then the song plays one line at
a time, on a loop and slowed down if you like, and you tap a key as each word
starts. Duets get a singer per line and background vocals can be marked word by
word. A preview shows the result at full speed before you send it.

No account is needed: your first lyric makes an anonymous one. Link Discord or
GitHub in **Settings ▸ Contributing** to put your name on your lyrics. Depending
on the account, a lyric goes live at once or after a reviewer approves it.
Everyone can vote on a lyric or report it from the source picker, and the
lyrics credit their authors under the last line. Contributors earn points on
the [leaderboard](https://limusic.app/lyrics/).

---

## Karaoke

Karaoke takes the vocals out of a song right on your computer, using AI models
from [Ultimate Vocal Remover](https://github.com/Anjok07/ultimatevocalremovergui).
Nothing is uploaded. It is still marked experimental while it's being tuned.

Turn it on with the switch under the lyrics. The first time, Limusic asks
before downloading a model (Light, Balanced or Best, swappable later in
**Settings ▸ Playback ▸ Karaoke**) and the runtime that runs it. After that the
playing song and the next two are prepared in the background, and the vocals
drop out the moment a song is ready, right where you are in it. Prepared songs
are kept on disk up to a size you choose, so they play straight away next time.

Light and Balanced keep up with playback on a processor; Best is meant for a
graphics card. The **Processor** setting picks one: on Windows Auto uses the
graphics card through DirectML, on Linux it's an opt-in through Vulkan (Intel,
AMD and NVIDIA), and on Apple Silicon an opt-in through CoreML. Songs over 15
minutes keep their vocals, and karaoke is off while a proxy is set.

---

## Listen Together

Synced listening with friends. Everyone streams their own audio from YouTube;
the room only relays play/pause, seeks, track changes and the queue. Rooms have
join codes and the host approves every join and every track suggestion.

Rooms run on the project's server by default. To host your own relay:

```bash
cargo run -p sync-server        # plain WebSocket on 0.0.0.0:8080
```

Front it with something that terminates TLS (Tailscale Funnel, Cloudflare
Tunnel), then paste the `wss://` URL into the Listen Together panel in the app.

Between capable clients, a host can turn on **Shared Listen Together control** in
Settings ▸ Integrations. Guests' Control API mutations are then forwarded to
that host and applied as if the host issued them; base clients still join and
suggest tracks, but cannot control playback. Queue rows keep both names when a
bot request crosses a room: the forwarding client and the bot's `requested_by`.
See [docs/CONTROL-API.md](docs/CONTROL-API.md#shared-listen-together-control) for
the opt-in rules and timeouts.

---

## Translations

Limusic is translated on [Weblate](https://hosted.weblate.org/engage/limusic/),
who host it free for libre projects.

<a href="https://hosted.weblate.org/engage/limusic/">
  <img src="https://hosted.weblate.org/widget/limusic/ui/multi-auto.svg" alt="Translation status">
</a>

Nineteen languages ship in the app today, and the badge above shows everything
else in flight.

**Translate on Weblate, not in a pull request.** Weblate keeps its own copy of
the catalogs, so a hand-edited `fr.json` merged here puts the two out of sync
and the next batch of real translations arrives as a merge conflict. Weblate
also shows you the English original beside each string, flags translations that
went stale when the English changed, checks that placeholders like `{count}`
survived, and opens the pull request for you. Anything untranslated falls back
to English in the app, so partial work is safe to submit.

`en.json` is the exception: it changes by hand, in whichever pull request
changes the UI. Switching a finished language on in the picker takes a small
code change too, see [CONTRIBUTING.md](CONTRIBUTING.md#translations).

---

## Building from Source

Fedora:

```bash
sudo dnf install mpv-libs mpv-libs-devel webkit2gtk4.1-devel \
  gcc gcc-c++ make openssl-devel librsvg2-devel
cd ui && pnpm install && cd ..
cargo tauri build
```

Windows and macOS instructions live in [docs/BUILD-PLATFORMS.md](docs/BUILD-PLATFORMS.md).

---

## How It Works, Briefly

- A pure Rust crate speaks YouTube's InnerTube API, impersonating several
  official client identities and falling back between them when one fails.
- YouTube's stream URLs are protected by obfuscated JavaScript (the signature
  cipher and the `n` parameter) and by BotGuard attestation. Limusic runs that
  JavaScript where it expects to run, in a real webview, hidden, and never lets
  any of it touch the UI process.
- Audio goes through libmpv: gapless transitions, an on-disk cache, and
  loudness normalization from YouTube's own metadata.
- The UI is a SvelteKit SPA that only ever talks to the Rust core. It never
  contacts YouTube itself.

---

## Star History

<a href="https://www.star-history.com/?repos=simohypers%2Flimusic&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=simohypers/limusic&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=simohypers/limusic&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=simohypers/limusic&type=date&legend=top-left" />
 </picture>
</a>

---

## Support

Limusic is free and stays free. If it earned a coffee,
[ko-fi.com/simohypers](https://ko-fi.com/simohypers) is where to leave one.

---

## Disclaimer

This project is not affiliated with, funded, authorized, endorsed by, or in
any way associated with YouTube, Google LLC, or any of their affiliates and
subsidiaries.

All trademarks, service marks, and intellectual property rights referenced in
this project belong to their respective owners.

---

## License

[GPL-3.0](LICENSE)

Karaoke uses the UVR-MDX-NET-Inst_HQ_3, UVR-MDX-NET-Inst_Main and UVR_MDXNET_3_9662 models from
[Ultimate Vocal Remover](https://github.com/Anjok07/ultimatevocalremovergui) by Anjok07 and aufr33 (MIT) and, on
Windows, ONNX Runtime and DirectML from Microsoft. See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
