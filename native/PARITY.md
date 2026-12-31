# What the app does, and what it still lacks

The app (`native/`) next to the Tauri app it replaced in 2.0 (D139 in [DECISIONS.md](DECISIONS.md)).
What is unchecked here is the work for 2.1 and later, keyboard focus first.

**Taking an item:** say which one on Discord or in a draft PR first, so two people don't build the
same screen. One item per PR, opened into `dev`. Tick it in your PR with the commit: a PR that
touches this list needs no issue.
Ticked items carry the commit that built them; a bare tick predates the list.

Every area was last checked against the Tauri app between 2026-12-12 and 2026-12-23, as its work
merged. A ticked item's commit says when.

## Overview

| Area | Status | Area | Status |
|---|---|---|---|
| [Platforms](#platforms) | Linux; Windows and macOS through beta users | [Music videos](#music-videos) | Done on Linux |
| [Engine, cipher, playback](#engine-cipher-playback) | Done | [Theater mode](#theater-mode) | Partial |
| [Accounts and sign-in](#accounts-and-sign-in) | Done | [Mini player](#mini-player) | Partial |
| [Shell and navigation](#shell-and-navigation) | Partial | [Comments](#comments) | Done (a tab only, D79) |
| [Keyboard shortcuts](#keyboard-shortcuts) | Partial | [Karaoke](#karaoke) | Done on Linux |
| [Home](#home) | Done | [Track and item menus](#track-and-item-menus) | Partial |
| [Search](#search) | Partial | [Save to playlist](#save-to-playlist) | Done |
| [Library](#library) | Done | [Create and edit playlist](#create-and-edit-playlist) | Done |
| [History](#history) | Done | [Listen Together](#listen-together) | Partial |
| [Album, playlist, artist pages](#album-playlist-and-artist-pages) | Done | [Spotify import](#spotify-import) | Done (not yet checked live) |
| [Stats](#stats) | Partial | [Lyrics editor, Limusic Lyrics](#lyrics-editor-and-limusic-lyrics) | Partial |
| [Player bar](#player-bar) | Partial | [Discord and scrobbling](#discord-and-scrobbling) | Partial |
| [Now playing view](#now-playing-view) | Partial | [Settings](#settings) | Partial |
| [Queue](#queue) | Partial | [System integration](#system-integration) | Partial |
| [Lyrics](#lyrics) | Partial | | |

## Platforms

Everything below was built and checked on Linux. Beta users on Windows and macOS report it starts,
plays and stays stable (2026-12-22); reports from both are still the most useful help: see "What to test" in
[README.md](README.md).

- [x] Linux on Wayland (Hyprland, NVIDIA)
- [ ] Linux on X11
- [ ] Linux on Intel or AMD graphics (music videos use VA-API there; only NVIDIA's decoder has run)
- [x] Windows 10 and 11: builds (`native.yml`)
- [ ] Windows: starts (testers, 2026-12-15), plays, sign-in window, media keys, window buttons
- [x] macOS on Apple Silicon: builds (`native-macos.yml`)
- [ ] macOS: starts (testers, 2026-12-15), plays, sign-in window, media keys, window buttons
- [ ] One app at a time on Windows and macOS: built on the Tauri app's own names (470a5df5),
      waiting on a tester to confirm it
- [ ] Music videos on Windows (WGL) and macOS (CGL): never run (D44)
- [ ] Zoom on Windows and macOS: the minimum growing with it, menus and the IME at the right place;
      macOS keeps its first window minimum (D103)
- [ ] A minimized window during a music video on X11, Windows and macOS (D44)
- [ ] Tray, launch at login (and into the tray) and the system title bar on Windows and macOS:
      built (59e7e396), never run (D117, D118). Launch at login on Windows did not start in beta.2
      (a tester, 2026-12-22: the entry held a `\\?\` path); fixed, waiting on a tester

## Foundation and shell

### Engine, cipher, playback

- [x] One engine in `crates/core`, shared with the Tauri app (fa6823f8)
- [x] Cipher on V8, no webview (abbbdb6a)
- [x] Play, skip, seek, queue
- [x] OS media keys and now playing, with shuffle and repeat on Linux and Windows (D166)
- [x] Toasts and loading skeletons
- [x] Memory and GPU memory level off however long you browse: covers held while drawn or recent
      (05506d35, D51)
- [x] Less memory at start and while playing (D78): Vulkan alone at start, a 16 MB cover cache,
      mpv without its Lua scripts; a video's contexts go 5 s after it leaves the screen (ef0b9e8e)
- [ ] Memory comes back down after a music video: Mesa and LLVM no longer load beside NVIDIA's EGL
      (28 MB); about 25 MB stays, 12 to 18 of it NVIDIA's own (D133)
- [ ] Memory comes back down after long lists (Liked songs), artist pages and song changes: artist
      and album pages do (D133); about 20 MB stays after a list of 1346, GPUI's layout table most
      likely (D136)
- [x] GPU memory falls to what is on screen a few seconds after each page, scroll or player view:
      Home at 1080p 44 MiB at rest and after browsing, was 98 and 162 (0f49c4d5, a04e673f, 608edfc5,
      D136)
- [x] Less work at rest, while playing and in a scroll: the media keys wait instead of polling, the
      search box and the theme's stylesheet are not read again on every frame, no scroll layers
      (eb45cf6c4, 8f93ac1e1, fdb70fa9d, abb3dcb65, D144)
- [ ] GPU memory on Windows: the GPUI layer there keeps two window-sized textures for paths and a
      third window buffer, both gone on Linux (D136)
- [ ] A music video's GPU memory on NVIDIA, about 220 MiB of it the driver's decoder: only decoding on
      the processor avoids it (D136)

### Shell and navigation

- [x] The window opens at the size and spot it was left at, on its screen, maximized or not (#1055, D197;
      not yet seen on Windows and macOS)
- [x] Own titlebar
- [x] Past the Tauri app (D77): the titlebar redesigned, a search field in the middle that opens
      with the typeahead and Ctrl+K named beside it, Discord and Last.fm status shown only once
      switched on, a filled Sign in button while signed out, the web's filled Discord mark (c2538068, c14ab45a, 389f35bf; merged edfabfc3)
- [x] Sidebar: Home, Search, Library, Settings and playlists
- [x] Back and forward
- [x] Account menu
- [x] Sidebar entry: Stats (91f702d7)
- [x] Past the Tauri app (D73): the library in sections that fold (Pinned, Recently played,
      Playlists, Albums, Artists), kind chips, find in the library, the playlists' sort, songs
      dropped on a playlist, play and pause on a cover, the playing playlist marked (653883bb)
- [x] New in the native app (D123): Hide Liked Music and Hide On Repeat in Settings, keeping them
      out of the sidebar, Library and Home (f1ef9bc3)
- [x] New in the native app (D138): Customize sidebar, the links, library sections and buttons
      switched on or off and dragged into order, a History link, and Hide from sidebar on any one
      card, with the sidebar itself as the preview (bc574c07)
- [x] New in the native app (D157): Customize layout, the top bar's icons dragged into order, taken
      off or added (links, bell, equalizer, sleep timer and more) on a copy of the bar, Discord,
      Last.fm and ListenBrainz shown while on or always, and a ListenBrainz button (65f4f5fe)
- [x] New in the native app (D200): My order, playlists, folders, a folder's cards and pins dragged
      between two rows, or moved by the menu (e1227875)
- [x] New in the native app (D202): Private session in the account menu and Settings, with its mark
      in the top bar while it is on (74d473c0)
- [x] Collapse the sidebar to icons, and always under 1024 px (653883bb)
- [x] Past the Tauri app (D124): folders of playlists, albums and artists, and folders in folders,
      as a tree in the sidebar that unfolds row by row, a page of their own, drag in and out with
      spring-open folders, and Move to folder in every card's menu (not yet by pen or finger)
- [x] Past the Tauri app (D126): a folder's own picture (picked, or dropped on its header), its
      page redrawn as an album's header over its colours, its kinds as badges and chips, a filter,
      a sort and grid or list, its folders as cards, Add from library for many at once, and cards
      that drag into other folders from the page
- [x] Past the Tauri app (D127): songs and videos in folders (from their menu, or dragged onto a
      folder), played from the folder's page with Play all and Shuffle all; Move to folder on the
      artist page and for anything not saved; a folder without a picture shows its glyph
- [x] Titlebar entry: Listen Together (b0a1861f)
- [x] Titlebar entry: Discord, with whether the Discord app is connected, and Last.fm (c2538068, D77)
- [x] New playlist button (8aa6a7cc)
- [x] Past the Tauri app: Arabic and Hebrew text, on one line, wrapped, cut short and in text
      fields, reads the same way on every system, by its own first letter (02d7a90e, a2fe38ee, D132; not yet
      seen on Windows and macOS)
- [x] Past the Tauri app: Arabic in the language picker (half translated, English for the rest), its
      sentences read from the right and its dates in Arabic; paragraphs, comments, lyrics and text
      fields in Arabic or Hebrew sit against the right edge. The layout itself is not mirrored, by
      decision (3a7341e9, c6f82b83, 42c792f0, D134; not yet seen on Windows and macOS)
- [x] Long translations stay in their space: Settings titles wrap before their control, the
      sidebar's chips wrap, labels beside a count or a button are cut, wide tab bars scroll (b341b122)
- [x] Command palette (18ffbefd)
- [x] Middle-click autoscroll, as WebView2 does on Windows: hold and drag, or click and move,
      both ways, every scroller (43dec62b; not yet checked on Windows)
- [x] On Linux a touchpad's page runs on after a flick, as it does on Windows and macOS; a tap,
      resting fingers, a key or the next scroll stops it (D196; resting fingers not yet tried on
      a real touchpad)
- [x] A pen or a finger on Windows, as WebView2: a drag scrolls and coasts, a tap clicks, a long
      press opens the menu, sliders and text fields keep their drags (e22dc2bb, D94; not yet
      checked on Windows)
- [ ] Reorder and drag by pen or finger: the queue, a track onto a playlist, the colour square,
      the lyric editor's grips (GPUI's `on_drag` is mouse-only, D94; to build, D107)
- [x] Zoom and scale, drawn by GPUI's own scale so it stays sharp: 50 to 300%, a step counting only
      where the window's floor fits the screen (a smaller screen draws the largest that fits, the
      chosen size coming back on a bigger one), Ctrl and the wheel, a touchpad's pinch, a bubble
      with the size and its buttons, the mini player growing with it (e560c991, D103)
- [x] Drag and drop import: a Spotify export zip, one of its JSON files or a CSV, dropped anywhere
      on the window (7ba7dfec)
- [x] Open link: a pasted link in the titlebar's field or the Ctrl+K palette, and the copied one
      offered there (c2538068, c14ab45a, D77). Spotify links: a playlist opens the import, a song plays
      its radio, an album or artist opens its page (7ba7dfec)
- [x] Open link from outside: `limusic-native <link>`, a link handed to the running app, and
      `limusic://` on macOS open the way a pasted one does (99f000ce)
- [x] New in the native app (D153): a song's link opened over a queue asks what to do with it: Play
      now (the queue carries on after it), Play next, Add to queue or Start radio
- [x] Update banner, with the download's progress and What's new (D86, 5d3a7e2b)
- [x] Changelog: one dialog, every native release's notes newest first, from Settings › About,
      the bell's Updated notice, the update banner, and once by itself after an update (D116,
      8bf6de7a)
- [x] Spotify nudge: a card under the empty Library's note (7ba7dfec)
- [x] Collaboration invite dialog (3c533021): shows the playlist before it asks, signs in from the dialog, takes an
      account already in straight to the playlist
- [x] Tray on Linux: click to show, close to tray (6a2d1585, D55)
- [x] Tray on Windows and macOS: left click shows the window, right click the menu; ✕ closes into
      the tray on Windows, into the Dock on macOS, Cmd+Q quits (#977) (59e7e396, D118; waiting on
      a Windows and a macOS tester)
- [x] Text on a page can be marked and copied, as in the webview: page headers, the player view and
      theater, comments, untimed lyrics, errors. Past the Tauri app: Copy on a right-click, and Copy
      line and Copy all lyrics on timed lyrics (D154)
- [x] Past the Tauri app: start at login waits in the tray only when an icon shows up within 10 s
      (a bar that starts after the app at login), and a single click restores on Windows (D117,
      D118)

### Keyboard shortcuts

- [x] F (fullscreen video), Esc, Alt+Left and Alt+Right
- [x] Space or `;`, seek, volume, mute, like, shuffle, repeat, next and previous, F5, player view,
      quit (320d10fa)
- [x] Shortcuts list (Ctrl+H) and its link in Settings (320d10fa, D46; merged 24879f5f)
- [x] Ctrl+K (18ffbefd). Past the Tauri app: your own playlists, albums, artists and songs above
      YouTube's answers, at once and offline (d9a61e70, D178, #834)
- [x] New in the native app (e08983a8, D175, #876): the shortcuts can be changed, by a click on their keys in the
      list; a key moves from the shortcut that had it, and tooltips show the ones in use
- [x] Zoom keys: Ctrl+plus, minus and 0, in the shortcuts list too (e560c991)
- [x] Page Up, Page Down, Home and End scroll the page, eased like the wheel (2851f5ae)
- [x] Global hotkeys and the Hotkeys settings tab, past the Tauri app (D104, c786e965): on Wayland
      through the desktop's portal (KDE, GNOME, Hyprland's `global` binds, copied from Settings), a
      card that says what a press did while the app is in the background, Like song as a new action,
      rows that light on a press and say where each key stands, the target playlist chosen in a
      searchable picker with covers (the web's dropdown of a long library was a wall of names)
- [ ] Global hotkeys checked on Windows, macOS, X11, KDE and GNOME (built on Hyprland only)

## Pages

### Home

- [x] Greeting hero, search box, pinned mood chips (4027473f)
- [x] Shelves with arrows, load more, back to top (74305e92)
- [x] Home design pass (D57): Top picks, shelves to the edge, chips that scroll away,
      Refresh in the header, no search box, the quieter card hover (4619467b); plain cards,
      song shelves as cards, wide video cards (510dee21)
- [x] Heavy rotation: this device's most played albums of 30 days, new in the native app (510dee21)
- [x] Third pass (D59): the header's light takes the playing cover's colours and drifts while music
      plays (e6954035); Home opens on its last feed and refreshes behind it (8d6ad561); a feed from
      the network fades in over its skeleton (756a8307); the card of what plays is marked
      (13cf6851); a shelf YouTube seeds shows its picture and strapline (d893ff8e)
- [x] Fourth pass (D60): Home's known shelves take shapes of their own: Trending ranked with big
      numbers (9a30b8da), New releases and Fresh finds led by a wide card in its colour with the
      release kind (4aabf650), Heavy rotation's play counts as big type (3c269799), featured and
      community playlists as wide tiles (650bb9a7), Listen again in bigger covers (b8818d8d)
- [x] Fifth pass (D61): Home loads up to two more feed pages when the first lacks the account's
      mixes, so Top picks leads with them, and drops YouTube shelves under four cards (6c5e1d36);
      every other shelf takes a shape from what it holds, never the one above it (2292cc20)
- [x] Quick picks as a paged grid of song tiles, four to a column (7629a716, the maintainer's call)
- [x] Playlist shelves as banners, tiles in each cover's colour or large cards, the least drawn
      first (D62, 941b1ec9)
- [x] Around this hour: the songs this device plays at this time of day, new in the native app
      (e3bd34f4)
- [x] Jump back in: the albums and playlists plays last started from, kept in `native_recents`
      (D5), as wide tiles after Top picks (7b6ed5ef)
- [x] Sixth pass (D63, 95346054): the mixes lead the shelves as mix cards and Top picks samples
      two from each shelf of albums or playlists; stations headed "Stations" with a STATION tag
      and no Play all; every New releases item a lead card; tiles name a playlist's kind too;
      Heavy rotation's count a tag on the cover
- [x] Seventh pass (D65): the avatar and the search box back in Home's header, Refresh in the
      titlebar beside back and forward, Trending's two-digit ranks on one line (0ea04ea9)
- [x] Typeahead under Home's search box, the Search page's own moved into `suggest` (84140890)
- [x] Eighth pass (D68, 61f17a9f): every row reaches the page's right edge, its cards growing when
      it falls short; Top picks dealt from each shelf up to ten; Heavy rotation up to twelve
      (fdc9d96a); lead cards and tiles as aura cards in their covers' own light; Latest from your
      artists, editorial cards of each artist's newest release on their banner, new in the native
      app
- [x] Ninth pass (D69, 7ca60932, bac36486): cards hover slower than rows; the aura baked to the card's shape, richer
      and without the mud; the lineup shows the artists' own photographs; the editorial card's
      play mark without the accent disc
- [x] From the community (d08e8cb6): the playlist owner's face before their name in the byline, not on the
      cover (D69)
- [x] Notifications, new in the native app (D88, 95497522): a bell in Home's header with the unread
      count, its card listing the update on offer, the update that installed, new releases from
      subscribed artists and reviewers' notes on the listener's Limusic Lyrics
- [x] The playing mark on every card, new in the native app (D112, 1e212a2e): Search, detail
      shelves and See all too, and a playlist's card while the queue plays from it
- [x] Edit Home, new in the native app (D110, 4cedf494): Home folds into a strip per section
      with its own covers, dragged into order (parting, gliding, scrolling at the edges, by pen
      and finger too) and switched off in place; undo, reset, all on or off from a bar at the
      foot; mood chips and the cover's light; a right-click on a section moves or hides it; a
      shelf moved up shows in its place at once from a copy kept from earlier feeds
- [x] Shortcuts, redrawn for the new Home (D100, a98ffa48): tiles in their covers' colour under the
      chips, the playing one marked, drag to reorder with the tiles parting and gliding, an empty
      grid's row of suggestions pinned with one click, the picker (playlists, recents, albums,
      artists; pins and unpins), a full grid that refuses; Jump back in skips what it holds
- [x] Your artists from Stats: the week's artists as a lineup of photo posters, their pages
      kept between sessions and read again after three days (D68, 61f17a9f)
- [x] See all list pages, past the web's grid (D112, 1e212a2e): the count, Play and Shuffle on a
      grid of songs, a filter, a sort (newest or oldest first where the cards name a year), grid
      or list; opened again it shows at once and reads again underneath, and a failed refresh keeps
      it; cards rise in over the skeleton

### Search

- [x] Wash, pinned field, chips, top result, shelves, card tabs (afe6016d)
- [x] Plays on rows (96c13f38)
- [x] Past the Tauri app (D155): one field that takes the cursor and links; All as a board (the top
      result's photo card beside ten songs, a video mosaic, albums beside artists, playlists by their
      covers); every other tab keeps loading as it scrolls; related searches; recent searches as pills
      with the picture of what they found; moods as posters of the covers inside them
- [x] Typeahead, recent searches, Moods & Genres with tile hovers and the browse grid page
      (1926f825, b80556b5, cf7257b4; merged a4e2359a)
- [x] Track selection (D160, f1754e2dc): the playlist's select mode over the songs' rows and the videos' cards,
      on All and on their own tabs. Past the Tauri app: one selection for songs and videos where it had
      two bars, Ctrl or Shift starts it, Escape leaves it, ticks stay as more results load, a
      right-click and a drag take every ticked song
- [x] Back and forward per search (515b5689)
- [x] Hide videos setting, in Settings › Playback (dcf6f9f51)
- [x] Right-click on suggestions (515b5689)
- [x] Explicit mark (515b5689)

### Library

- [x] Tabs: All, Playlists, Albums, Artists, Songs, Uploads, Local (f72c0323, 1ae2be02)
- [x] New playlist button (8aa6a7cc)
- [x] Import button (7ba7dfec)
- [x] Subscriptions: Artists splits into Artists and Subscriptions (c95feab5)
- [x] Uploads: Songs and Albums (c95feab5; the web's All, the first twenty of each, is left out)
- [x] Remove from library: the card menu's library row, Save, Remove or In library, on every
      album, artist and playlist card (d77aadd6)
- [x] Remove from library on Songs rows: the row's library token, or an unlike (c95feab5)
- [x] Save to library and Remove from library in every song's menu, the player's and the queue's
      (f5295ee1e, #1098); past the Tauri app: a search row's token is asked for on the click, not
      each time its menu opens, a stale one is replaced, and Library's Songs shows the change at once
- [ ] A like or unlike from another list shows in Library's Songs without a refresh: a liked song
      is in that list too
- [x] Filter on every list of cards (c95feab5)
- [x] Local folders: add, remove, rescan (1ae2be02)
- [x] New in the native app (c95feab5): All is an overview (Liked Music, On Repeat, the most
      played and newest saved as Top picks cards, then Recently played as editorial cards,
      Playlists, Albums, Artists); every list of cards
      sorts (Recently added, Recently played, Most played, Title, Artist or Creator) and shows as
      a grid or a list
- [x] Local playlists: the Tauri app's playlists on this machine list, open and play here from the
      same profile; their labels and On Repeat's in the app's language (91236e8b)
- [x] New in the native app (91236e8b, D108): a playlist on this machine exports as a playlist file
      (M3U8) and any playlist file imports as one (New playlist, an empty Playlists tab, or a file
      dropped on the window), offline; Playlists splits into All, YouTube Music and On this device
      when there are both; an empty Playlists tab offers New playlist and Import a file (signed out
      it says no account is needed); your own empty playlist says how to fill it, with Search; the
      hotkey target picker marks playlists on this machine
- [x] The library saved on this machine (D120, ce9ea57d): playlists, albums and artists saved while
      signed out, the Tauri app's among them, show in every list of the library, open, play and
      leave it; signed out, Save keeps a card here (a card's menu, a playlist's ⋮, an artist's
      heart) instead of needing an account. Past the Tauri app: the album page's ⋮ has the library
      button

### History

- [x] Day buckets with pinned headings, sleeves over a wash (d4c076f1, 4677365e; merged 41cf2645)
- [x] Shuffle, Play all, filter
- [x] Button in Library's header, beside Import (D110; the Tauri app has it in Home's header)

### Album, playlist and artist pages

- [x] Each page's own header and layout (f806d951, 2ce1f348)
- [x] Past the Tauri app (D66): album and playlist headers with a big cover, a title sized to
      fit, the maker's picture and name, the facts as badges, a compact layout for narrow
      windows, the filter and sort under the header (978c7f31, c84198b9)
- [x] Past the Tauri app (D71): the artist page's photograph hero with the name sized to fit,
      the facts as badges (total views and your plays new), round Play, heart (subscribe) and ⋯;
      top songs ranked beside the latest release and the artist's radio; an About block at the end;
      artist cards with their photograph clear at rest and the name on a shadow (45309b72, 5f21d47d)
- [x] Plays column (96c13f38)
- [x] Play, shuffle, radio
- [x] The header's Play is Pause while the queue plays the page, On Repeat's too, and resumes it
      (ccd35ea93, #1096)
- [x] So is the Play button of every card: shelves, Library, shortcuts, the top result, the sidebar
      (#1100)
- [x] Header menus: Save to library (playlist), Save to playlist (album and list), Share,
      Subscribe (artist)
- [x] Song filter (cc98e0f8)
- [x] Sort: YouTube's order where it offers a menu (stored on your own playlist), the rest ordered
      here over the whole list, Play waiting for it (5b0aef23)
- [x] Column chooser: the header, pinned once it scrolls up, and its picker; one choice for every
      list, columns giving way as the list narrows (1a359b46)
- [x] The page menu's Play next and Add to queue in the sort on screen, and Play and Shuffle with
      them; past the Tauri app (D137), all of a long playlist and not only what has loaded (766952a0)
- [x] Scroll to bottom, beside the sort: a glide that waits for the rest of a long list and gives
      way to the wheel (766952a0)
- [x] Past the Tauri app (D67): rows' saved-in-your-playlists mark with its card and a liked mark
      after the title, artist and album links, bold titles, the ⋯ and length always shown, the
      cells centred (09d95a77)
- [x] Rows' like and dislike buttons, under the pointer as on the web; the liked mark stays (766952a0,
      D137)
- [x] Date added's full date and time on hover; past the Tauri app (D113): recent ones read Today,
      Yesterday or the weekday, and Added by names who (746e54a6)
- [x] Multi-select: the header's toggle, Shift ranges, Select all walking a long playlist, and
      the bar's play next, add to queue, save to playlist, remove (your playlist), play on repeat
      (8a594e6c)
- [x] Multi-select: Ctrl or Shift on a row starts it, Escape leaves it, and a ticked row's menu queues
      every ticked song (D160, f1754e2dc)
- [x] Multi-select: Remove on Liked Music, an unlike per song, paced and fifty at most (766952a0, D137)
- [x] Now playing pill on the playlist page, and on albums; it leads to the copy that is playing when
      a song is in the list twice (766952a0, D137)
- [x] Edit and delete playlist (8aa6a7cc)
- [x] Drag to reorder, by mouse, pen or finger; past the Tauri app (D137), ticked songs move together,
      a filtered list too, Move to the top and bottom in the row's menu, and moves never wait for
      each other (766952a0)
- [x] Suggestions: the shelf at the list's foot and the corner dock with its tray; past the Tauri
      app (D113), a pick's place goes to the next suggestion, the song lands lit (746e54a6)
- [x] Appears on, with the releases ahead of the related artists, kept for the session (746e54a6)
- [x] Block artist (68072505)
- [x] Share
- [x] Add shortcut (every card, page and track menu, D100, a98ffa48)
- [x] Dynamic shuffle (789b0818)
- [x] Explicit mark on rows (1a359b46), saying Explicit on hover (746e54a6)
- [x] Spotify playlist update: the "From Spotify" badge updates it, the menu turns "Keep up to date"
      on and off (7ba7dfec)
- [x] A list YouTube made plays the song where it holds the music video, one search a song as it comes
      up, unless videos are played first (discussion 848, D170)
- [x] Shuffle songs you haven't heard, in an artist's ⋮ (discussion 881, D171)

### Stats

- [x] Stats page: ranges, tops, charts, clear history (91f702d7, D53)
- [x] New in the native app (0473b66e, D179, #867): YouTube Music plays from a Google Takeout
- [ ] Stats: the donut's own hover tooltip and its tween (the legend's tooltips stand in)
- [ ] Stats: numbers grouped by the language ("1,234 plays")
- The Recap (slideshow and banner) is not ported (D96)

## Player

### Player bar

- [x] Transport, seek, volume (wheel too), heart, shuffle with the dynamic mark, repeat (48f11b1f,
      eaea889f)
- [x] Track menu, links, queue, lyrics and player buttons (48f11b1f, eaea889f)
- [x] Autoplay ∞ and dynamic shuffle ★ by the title (cbc50704)
- [x] Dislike, in the mini player and not the bar (6d076d35, D54)
- [x] Tempo, pitch and reverb: the dialog, its button, and its entry in the player's ⋮ menus
      (87b5b90b)
- [x] An equalizer, which the Tauri app never had: sliders or free points over the live spectrum,
      headphone corrections, in the player's ⋮ menus and Settings › Playback (76ebcd12, D150)
- [x] Refined past the Tauri bar: a card floating over the page, centred in the window with the
      side panels running under it, its edge in the accent; the cover opens the album; buttons grouped (modes with a dot,
      views in a well, the sound) and the tempo dialog in the ⋮ menu; the saved mark by the title;
      a seek fill that glides between ticks; shortcut chips in tooltips (D72)
- [x] New in the native app (e39a4f7a, D177, #852): a long video's chapters on every seek bar, a gap where each
      starts and its title under the pointer
- [x] The bar docked under the page as in the Tauri app, a switch in Settings (6d211fb1, D201)
- [x] The volume as a standing slider over the speaker where the bar has no room for a flat one (1b5576ed)
- [x] The equalizer exported as a filter file, which the import and other equalizers read
      (1b5576ed)
- [x] Clear of the right-hand column when the window has room, the column running to the foot;
      the volume slider narrows before it leaves (ae871727, D80)
- [x] Speed: the episode's rate chip in place of shuffle, its panel showing the time left at each
      speed and the skip lengths; shuffle stays while another device plays (4519587d, D109)
- [x] Karaoke: its switch is in the lyrics footer, as on the web; the lyrics button carries a dot
      while it is on, destructive when the song playing could not be prepared (86ec94f2, D83)
- [x] Device picker: the device link (D99), and under This computer the sound outputs of the
      driver playing, a pick kept per computer, an unplugged one played through the default until
      it is back (4519587d, 2a401fbc, D109)
- [ ] Sound outputs checked on Windows and macOS, and a real unplug and replug
- [x] Skip N seconds: 5, 10, 15, 30 or 60 each way, set from the speed panel or a right-click,
      shared by the bar, theater and the mini player; on a narrow bar prev/next fold first (4519587d)

Theater mode opens from the titlebar, as in the Tauri app.

### Now playing view

- [x] New and classic layouts, tabbed and untabbed (3f9b564d)
- [x] Lit room, links, heart, menu, cover lyric line (3f9b564d)
- [x] Comments tab (71991add, D79)
- [x] The Tauri app's switches: album and year line, ambient light, click on empty space
      (41cc5535)
- [x] Romanized cover line (2399c762)
- [x] Adaptive colours: the cover's colour as the accent and in the fills, in one step (e81afa66, D75)
- [x] Open the player when you press play, and Artwork background (07752cd5). Past the Tauri app:
      turning the background off or on fades the room rather than snapping it, and no wash is
      baked from a music video while it is off

### Queue

- [x] Playing from, rows, autoplay divider, in the panel and the player tab
- [x] Remove (row menu), drag to reorder, Autoplay switch, Back to, Clear queue (merged 224735bf)
- [x] Time left, queue-ends line, gliding Now playing pill, dynamic shuffle star (merged 224735bf)
- [x] Past the Tauri app (D64): source cover, shuffle, repeat and autoplay buttons, save queue to
      playlist, Clear queue as an icon, the playing row on a card, "until 5:00 PM" (ebea0a59)
- [x] Past the Tauri app (D64): block headings, "Playing from" follows an added album, Clear
      added songs or the entire queue with Back to as its undo (9b5c4a62)
- [x] Past the Tauri app: multi-select, in the side panel, the player's tab and theater: Shift
      ranges, Select all, Play next, Add to playlist and Remove on the ticked rows, dragging one
      moves them all, and the ticks follow their songs as the queue plays on or changes (bb9cee1e);
      ticked neighbours are one shape, there and on album and playlist pages, an action ends the
      selection, and rows glide to their new places (87940051)
- [x] Pin to top (the sidebar's playlist pin, in the Tauri app): six, any kind (653883bb)
- [x] Duplicate prevention (ab807289: `insert_queued` moves a copy waiting in the manual block;
      `prevent_duplicates` also drops copies elsewhere)
- [ ] Row arrive and leave motion

### Lyrics

- [x] Plain, line-synced and word-synced lyrics with the sweep, attribution
- [x] Feathered sweep, held-note crest and halo, background vocals, duets and singer names,
      background vocals that start after their line sweep on time (6240a71b, da3359eb, 64e1ee34,
      31416ad4)
- [x] Romanized and translated lines, text size, line scale and fade, staggered glide, note pulse
      (d2118ecd; merged 21aa7d7e)
- [x] Footer: source picker, timing offset, search by title, translation, romanized and size
      switches, Find lyrics on a song with none (2463eace, ca886e48; merged 75777ac7)
- [x] Timing for every song at once, for headphones and speakers that lag, in the display panel and
      Settings; a step is a tenth of a second, and both timings can be typed (#974, D187)
- [x] Footer: the karaoke switch, its preparing ring and the panel under its chevron (86ec94f2)
- [x] Footer: the picker's lyric editor row, knowing about a draft (5ca4c572)
- [ ] Footer: decimal mark, percent and the credited names' "and" in the app's language (a point,
      "115%" and commas for now)
- [x] LRC save and load, past the Tauri app (D159): a lyric file loads for the song playing, from the
      picker or dropped on the lyrics (the web's went into the editor alone); the listener's own lyrics
      save as an LRC with the timing nudge in it
- [x] Rate and report, past the Tauri app (D159): the author sees the counts too, a second click on a
      thumb is never lost, and what was reported stays reported when the picker is opened again
- [x] Lyric settings: sources list (by mouse, pen or finger, or a row's menu), cover-line switches
      (c6c7a300)
- [x] Whole-line highlighting switch (#825, from dev 2026-12-12) (c6c7a300)
- [x] Lyric styling, past the Tauri app's Enhanced Lyrics card (D114, D115): the footer's display
      popover with text size, Highlight (Sweep, Word, Line), accent colour and guessed word timing
      for line-synced lyrics (db3b8302)
- [x] Translated into the listener's language, past the Tauri app (D185, #849, #1031): by Google or the
      listener's own AI, off until switched on, lit along with the words sung, in the side panel, the now
      playing view, theater and the mini player
- [x] A video's own subtitles as its translation, before any translator, and as its lyrics when no source
      has them, past the Tauri app (D219)
- [x] Word animations, glow, intensity, colours and a Crisp highlight, with a sample line, in the
      footer's popover and in Settings › Playback; the Tauri app's own picks come over (D151)
- [x] Changing the Highlight or guessed word timing turns the line being sung from one look into the
      other, in every layout (D186)

### Music videos

- [x] Stage, classic layout, fullscreen, Song/Video switch, settings (cbb79f3a, 280aa956, 48fae1d0,
      6a2c2f41; D44)
- [x] Fullscreen is theater mode's cinema (D48)
- [x] A paused video keeps its picture through a seek and on coming back to the player (70a701979, D44)
- [x] A video plays through one GPU texture: 9% less work for the main thread, 10 MB less RAM and GPU
      memory (552d97454, D146)

Windows and macOS are under [Platforms](#platforms).

### Theater mode

- [x] Titlebar button, fullscreen, stage with cover or video, title rise (461bb886, 28a41b8b;
      merged 4ea3e9e7, D48)
- [x] Lyrics and queue columns, dock, calm after 3.5 s with the hairline, Up next, clock and its
      settings, cinema, Esc and F
- [x] Hidden pointer in calm on macOS and Windows, from the same state that hides the chrome; not
      yet seen on Windows (D98)
- [ ] Hidden pointer in calm on Linux (GPUI's Linux backends hide it on typing only)
- [x] Ambient light: theater's room takes the video's colours as the player view's does
- [x] Episode speed and skips, the same chip and lengths as the bar (4519587d)
- [x] The wave scrubber, under Material You (05c307ce)
- [x] Karaoke dot, on the lyrics button while the column is closed (86ec94f2)

### Mini player

- [x] The window, full and compact: transport, seek, volume, like and dislike, the next songs,
      lyrics, episode skips, back to the app (6d076d35, D54)
- [x] Wayland: a fixed-size window that tiling compositors float; GNOME and X11 get the same
      plain window (D54, D92)
- [ ] Checked on Windows and macOS (a `PopUp` window; the macOS window buttons pushed out of the
      frame)
- [ ] Compact keeps the nearest screen corner (GPUI cannot move a window)
- [x] Dragged on Wayland, by the compositor (99c03890, D92)
- [ ] Always on top on X11 (on Wayland only a compositor rule can, D92)
- [ ] No Windows 11 border around the card (51340c96, built, not yet checked on Windows)
- [ ] Dragged on Windows: GPUI's window move does nothing there, so the card asks Windows itself
      (built, not yet checked on Windows)
- [x] Lyrics are the app's own view: word by word, readings, translations, text size, colours and
      animations, moving on a line together (D186)
- [x] A long title or artist scrolls, in the full and the compact card; the wave scrubber, under
      Material You (05c307ce)

### Comments

- [x] Tab: sort, paging, replies, like and dislike, post, reply, edit, delete, long comments cut
      to five lines, timecodes that jump the track (71991add, D79)
- [x] With the player's tabs turned off, comments show nowhere: kept that way, the maintainer's
      call (D106)

### Karaoke

- [x] On and off from the lyrics footer; the panel with the song playing and the next two, their
      progress and time left, the quality, why it cannot run, retry (86ec94f2)
- [x] Setup: the three tiers, sizes, what downloading means, the credit; downloads, cancels and
      turns karaoke on once the model lands (86ec94f2)
- [x] Settings, Playback: every tier on a line of its own (pick, fetch, cancel, delete; only the
      model in use is locked), cache limit and size, processor, status, credit; Data's storage rows
      clear the cache and open the tiers (86ec94f2, D83)
- [x] How much of the vocals stays, 0 to 100%, on a slider in the panel (#862, D168)
- [ ] Checked on Windows (DirectML, the VC++ runtime notice) and macOS
- [ ] Clears failed songs again when the network comes back (the web listens for `online`)

## Menus and dialogs

### Track and item menus

- [x] Track menu (right-click and ⋯): play next, add to queue, save to playlist, like, go to artist
      or album, radio
- [x] Card menus
- [x] Quick-action strip, one-click "Add to" last playlist, playlist submenu, dislike, named
      Play and Shuffle, copy link, an artists submenu, an album's artist (better than the web,
      D58; feeee7e7)
- [x] Block artist (68072505)
- [x] Copy name: title, artists, each artist, album (D154)
- [x] Edit scrobble (c9ca701a): opens Settings › Scrobbling with that song's edit ready to type in
- [x] Share (track, card and page menus, one dialog)
- [x] Add shortcut (every card, page and track menu, D100, a98ffa48)
- [x] Remove from playlist or queue (573fa035; the queue's was already there)
- [x] Remove from this playlist on a queue row and in the menus of the player bar, the now playing
      view and theater, while your playlist plays (#1049). It leaves the open page and the queue too;
      a song added by hand is not offered it

### Save to playlist

- [x] Dialog, filter as you type, one click adds (28c21db2)
- [x] Multi-select (c6d910de)
- [x] Duplicates step (c6d910de)
- [x] New playlist row (8aa6a7cc)

### Create and edit playlist

- [x] New playlist (account or device) (8aa6a7cc)
- [x] Edit name, description, cover, privacy, collaborate (8aa6a7cc)
- [x] Delete (8aa6a7cc)
- [x] Turning collaboration on or off reads the rows again: who added each, which ones you may
      remove (3c533021)

## Accounts and features

### Accounts and sign-in

- [x] Google sign-in window through the `limusic-login` helper, cookie paste (686edf88, 89c89de5,
      e1e7eb21; D43)
- [x] Several accounts, channel picker, cancel

### Listen Together

- [x] Join with a code or a pasted link, host, the waiting screen, the change-server panel
      (b0a1861f)
- [x] The room: invite with copy code and copy link, now playing, people with make host and
      remove, join requests, suggestions, auto-admit and guest-control switches, re-sync, leave
      (b0a1861f)
- [x] Titlebar button with the in-room dot; "joined" and engine notices as toasts (b0a1861f). The
      dot does not ping: a ping redraws the window every frame for as long as the room lasts
- [x] Room links from outside (`limusic://listen/...`), an invite page's Open in Limusic: the Windows
      setup and the .deb and .rpm register them, as the macOS bundle did; an AppImage has them once a
      launcher tool adds it to the menu, as in the Tauri app
- [x] Who added each song in the room's queue, with the names of the Tauri app's pills and, past it,
      a face for everyone: bundled pictures, their own covers or a colour (D213)
- [x] The list of people is who is here: closing the app leaves the room, and the server says when a
      dropped connection's place is given up
- [x] A guest is kept in step with the host all the time, a friend is called into the room from the title
      bar, the Friends panel and their menu (D216)

### Spotify import

- [x] The import dialog: a public link or the account's data export (zip, JSON, or a CSV from
      Exportify, TuneMyMusic or Soundiiz), lists to pick, paced matching, review with a picker,
      playlists made on the account or this device, kept up to date with Spotify (d550a20f,
      7ba7dfec). Not yet checked against live Spotify and YouTube Music
- [x] The progress pill in the sidebar, an icon with a tooltip on the narrow rail (7ba7dfec)
- [x] The background "keep up to date" pass runs in the native app too, from the engine (4c35acc5)
- [x] Past the Tauri app (D39): the time left counts the hourly search budget and says when it
      ends past an hour and a half; a match to check says what differs (length, artist, version); a
      link imported before offers to update that playlist instead of making a copy; a Spotify link
      on the clipboard fills the field; a row's picker opens in the row and takes a pasted YouTube
      link; Change drops to an icon in a narrow window; Try again waits out a cooldown; a lost
      connection reads as one (e666f593, 7ba7dfec, 8d9ddecf)

### Lyrics editor and Limusic Lyrics

- [x] Editor, redesigned, with undo, copied timing, moving word blocks, a line filter, lines added
      above, lines moved, 0.25x and named singers (D89; 5ca4c572)
- [x] Limusic account: link a name, rename, sign out, in Contributing (5ca4c572)
- [x] Contributing tab: the account's points, lyrics, live count and views, every lyric sent with
      its status and views, the drafts on this device, the Tauri app's unnamed ones named (D90;
      99cbae29, 5ca4c572, 2d272dbb)
- [x] Lyric drafts say where they stand, beyond the Tauri app's New / Editing published: turned
      down, live lyric changed or song has lyrics now, waiting for review, ready to send, in
      progress, each with a tooltip; the kind, when it was saved and a bar of lines timed; the
      lyrics picker says when a draft is ready (80e34de6)
- [x] The bell: a note's click opens Contributing, plain approvals say the lyric is live, a lyric
      passing a view milestone is a notice (D90; 5ca4c572)
- [x] The bell card clears: Clear all in its header, a dismiss button on each notice's hover, a
      count of what is new, unread rows washed in primary (e1167cd1)
- [ ] Contributing lists the reviewers' notes too, and signing in or out asks the bell for its
      notes at once (it asks 90 s after launch and every six hours)
- [x] Editor: the reviewer's "Fix before approving": the editor opens on the submission, keeps
      no draft, and approves under the author's name (D93; 4ea6d3cc)
- [x] Editor: the wheel over the line goes through the lines (#1013); a dash on its own is no word
      to tap (#831); a singer's name has room for the role they sing (#909)
- [x] Two people send the same new song: the queue counts the versions waiting, and the one whose
      version was closed because another went live is told and can send theirs on top (D188)
- [x] Editor studio pass: the stage, timeline, dock and line sheet; a held word keeps its track's
      scale and snaps to its neighbours; a dragged word pushes the ones it meets; a preview that
      fills the page; a start screen of one aligned column; fits the window minimum; the lead and
      background word sung together both lit (D91; 907759f2, 31416ad4)
- [x] Team page for admins and review leads: staff and top contributors with review records, role
      changes, bans, a name search; opened from Contributing (D91; 907759f2)
- [x] Review page: queue and submission side by side, filters with counts, numbered lines with an
      edit's changes marked in place, "Worth a look" checks, five seconds to undo a decision,
      combinable reject reasons, keys; opened from Contributing (D93; 4ea6d3cc)
- [x] Review page: the queue stays where it was scrolled through decisions, polls and a fix; a
      reported lyric opens again instead of saying another reviewer decided it (26f33117)
- [x] Hindi, Marathi, Nepali, Punjabi, Gujarati, Bengali, Odia, Tamil, Telugu, Kannada and Malayalam
      lyrics get a romanized line, for reviewers and in the player (`romanize/indic.rs`, 32139f8e)
- [x] Contributing draws a skeleton until the service says who is signed in, never the signed-out
      page (26f33117)
- [ ] Review page: the blurred cover behind the header the web page has

### Discord and scrobbling

- [x] Discord settings tab with every option and a live card preview (b9cfa090)
- [x] Scrobbling tab: Last.fm and ListenBrainz sign-in, options, rules, edits, live preview
      (319ac7e0)
- [x] Scrobbling: import rules, edits and blocks from Pano Scrobbler and Web Scrobbler files, picked
      or dropped, shown and asked about before anything is written (e9a49b15, D163). Past the Tauri app: Pano's
      older exports, Web Scrobbler's blocked tags, what cannot come over named with its reason, and
      several rules it read wrong (order, first match only, `$1st`, JavaScript's `\w`)
- [ ] Scrobbling: counts grouped by the language ("1,234 scrobbles"), as Stats lacks too
- [x] Sidebar Discord entry (653883bb)

## Settings and system

### Settings

- [x] Own view: rail with a gliding pill, search across every row, centred fading dialogs
      (eb4c2594, D49)
- [x] General: language, history, play on startup, stream clients
- [x] Appearance: theme presets, mode, accent swatches and colour picker, tint, roundness,
      interface and heading fonts, player layout, tabbed, live preview, reset (8f1a9203)
- [x] Playback: every switch, crossfade length, blocked artists, word lyrics (dcf6f9f5, eb4c2594)
- [x] New in the native app: Crossfade when you change songs, off to fade only at a song's own end. A
      song on repeat by itself never fades into itself
- [x] New in the native app: Keep albums continuous, no fade between songs of one album in its own order. They
      play without a gap, as with crossfade off, and the last one fades into what comes next (D#1090)
- [x] Data and storage (proxy, usage), About, Discord (b9cfa090; merged 2715719e)
- [x] Scrobbling (319ac7e0)
- [x] Contributing (5ca4c572)
- [x] Tabs: Devices, the device link's home (D99, 2ec25a80)
- [x] Tabs: Hotkeys (D104, c786e965)
- [x] Back up and restore this install's data, and automatic backups on an interval (#820, #946,
      from dev 2026-12-12), on the engine the Tauri app now shares; a restore lists the automatic
      backups by date, a dropped backup file opens its restore, a failing schedule stays in the
      bell (563f54fa, D97)
- [x] General: close to tray, on Linux (6a2d1585) and Windows (59e7e396); macOS closes into the Dock
- [x] General: song notifications and "Also while using Limusic" (D116, 8bf6de7a)
- [x] General: Launch on startup, Launch to tray on startup under it, Use system title bar
      (59e7e396, D117, D118). Past the Tauri app: one login entry shared with it, the path quoted,
      the switch greyed out with the reason in a build no installer put there, and set at launch
      to what the system holds; the title bar switches without a restart, and says so where the
      desktop draws no frames (GNOME). Windows and macOS waiting on a tester
- [x] About: Copy and Save diagnostics (41e355fb). One report for both apps, its redaction in
      core. Past the Tauri app: a long run keeps its opening lines (GPU and renderer) above the
      tail, the tail is read from the file's end, built off the main thread, a toast says what to
      do with it, and the bug form carries the full redacted summary
- [x] About: Check for updates, which says "up to date" only after a check answered, and the
      update banner switch (shared with the Tauri app). Beta versions, under the same key as there (D195)
- [x] Appearance: Adapt colors to artwork (e81afa66, D75)
- [x] Appearance: Material You (cdaead08, D130): the preset's palette, reseeded by the accent or the
      cover; its frame (titlebar and sidebar in one colour, the page a sheet with a rounded corner),
      solid rounded side panels, pill navigation and a play button that squares off while playing;
      the Tauri app's choice of it comes over
- [x] Appearance: Material You's M3 wavy seek line (player bar, mini player, theater; 05c307ce,
      8054758d), its volume and Settings sliders, switches, the buttons' press morph and outline
      colour, the shuffle and repeat pills (33be2269), filled inputs and selects, 28 px dialogs,
      20 px popovers and its Settings rail, cards and tabs (25e265e3). Not ported: the seek line's
      keyboard focus ring (no slider here takes focus)
- [x] Appearance: font files, copied into the data folder so the original can move, named by
      the family inside the file (weights of one family join one entry) (0f4ae4a6). No WOFF yet
- [x] Appearance: Interface scale, the web's stepper, its plus greyed out with the reason where the
      screen has no room (e560c991)
- [x] Moving over from the Tauri app (D120, ce9ea57d): its theme, accent, tint, roundness, fonts and
      loaded font files, player and theater switches, zoom, track columns, lyric switches, playlist
      sorts, effect presets, Listen Together name, the sidebar's fold and pins, Shortcuts, Edit
      Home and saved library come over once, never over a setting made here; what has no place here
      is logged. Light or dark waits on the Tauri app copying it (packet S4)
- [x] Appearance: Blur playlist headers (07752cd5), baked once from the small cover rather than
      blurred live, the full-size picture never fetched while it is on
- [x] Beyond the Tauri app: Playback › Hide AI-generated music, off by default (a2fbe966, D128): two
      community lists from our server, how fresh they are, their credits and the listener's
      corrections in Settings; AI rows dropped where YouTube picks, folded behind one line in
      search and other people's playlists (Play leaves them out too), badged everywhere else; an
      AI artist's page offers Not AI and a report form; Mark as AI in track and artist menus
- [x] Appearance: the Now playing button's switch, for the queue and the playlist page (766952a0)
- [x] Appearance: app icon (D147, 276f33b4): one picked in the Tauri app is worn from the first launch.
      Beyond the Tauri app: any picture format and shape, the Start menu, desktop and pinned taskbar
      shortcuts on Windows, the launcher on Linux, Wayland windows, the logo in the app, and all of
      it kept after the app quits; found by Settings' search. Windows and macOS waiting on a
      tester
- [x] Appearance: wallpaper palette from Matugen, wallust or pywal (136e4c3d, D176): the Tauri app's file and
      templates, followed through a link too, over every theme
- [x] Playback: lyric sources (c6c7a300d), ambient light, Experimental badges
- [x] Keyboard: a playlist's songs and their menu without the mouse (35613d0b, D210). Past the Tauri app: the list is
      one Tab instead of one per song, the arrows, Page Up, Page Down, Home and End move in it, the menu key opens
      the row's menu, and the focus comes back to the row
- [ ] Keyboard focus through the other lists (album, artist, search, library, queue, sidebar), the suggestions
      under a playlist, card shelves and presets, on the same rule (SCREENS.md rule 24); select mode's Ctrl+A

### System integration

- [x] OS media keys and now playing (engine)
- [x] Tray menu: show, play or pause, next, previous, restart, quit, translated (6a2d1585)
- [x] Windows taskbar preview buttons: previous, play or pause, next, with translated tooltips,
      greyed out while nothing is loaded (b969a614; waiting on a Windows tester)
- [x] Song notifications: closed before the next so skips leave one up; Windows files them under
      the app's own id (D116, 8bf6de7a; Windows and macOS waiting on a tester)
- [x] Global hotkeys (D104, c786e965)
- [x] Device link: the player bar's devices button and picker, Settings › Devices, moving the music
      between devices, the bar as another device's remote, history shared, the share question;
      beyond the web, a computer can enter a code so several computers and phones share one link,
      and an offline device says when it was last seen (D99, 4cde8649)
- [x] New in the native app: a sleep timer in the player's ⋮ menus, up to two hours or to the end of
      the song, fading out before it pauses, with a pill counting down in the bar and theater while
      it runs (D145, #1023; macOS waiting on a tester)
- [ ] While the bar shows another device, its song has no album, year or artist links: the link
      sends an id, a title, the artist line, a cover and a length. A song a phone starts on this
      computer has them, from YouTube's own row
- [x] Recent searches and the look shared with linked devices, with Appearance's Match switch; beyond
      1.6, a face of this computer's stays when a look names none, and searches come over with their
      removals (D158, 35de2de4)
- [x] Updater: preview releases on a channel of their own, signed, swapped in beside the binary
      and restarted (D86, 5d3a7e2b)
- [x] Packaging: a macOS `.app` with libmpv inside (no Homebrew), a Windows per-user setup, a Linux
      AppImage, each updating itself in that shape (D87, 79577d61)
- [x] New in the native app (D129, e981ee19): a .deb and an .rpm in every release beside the AppImage,
      their dependencies read from the binaries; installed and started from bare Ubuntu 24.04,
      Debian 13 and Fedora 44
- [x] New in the native app (D218): the AppImage, .deb and .rpm for ARM too, and a portable .zip for
      Windows with the profile beside the exe
- [ ] The portable .zip and the ARM builds tried by someone who has the machine
- [ ] The updater checked on Windows and macOS (an update from one preview to the next)
- [x] New in the native app (D119, 6615a1f1): Settings › About's Back to the classic app, which
      opens a classic install found beside this one or puts the classic app's newest release in
      this copy's place; `--self-check`, `LIMUSIC_SWITCH` and the `native_front`/`native_exe` rows
      for the classic app's Try the new Limusic
- [x] New in the native app (D121, 552363d6): users read Limusic Beta (window, About, tray,
      notifications, menu entries, installer, bundle name) over the alphas' ids; the AppImage
      started without libmpv or on too old a glibc says which package to install instead of
      failing silently, checked on Debian 13 with and without libmpv2
- [x] New in the native app (D140): on Windows it uninstalls the classic app on its second good
      start, keeping the profile, launch at login, desktop shortcuts and taskbar pins; proved on
      every push against the real 1.5.0 setup (be0110ac)
- [ ] The switch both ways checked on Windows and macOS (classic to native and back), and on Linux
      with a classic package installed
