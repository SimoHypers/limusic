# Limusic on GPUI

A second front-end for Limusic, drawn with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) (the UI
framework Zed is built on) instead of a webview. It runs on the same engine as the app you have (`crates/core`):
the same playback, accounts, library and settings.

It is optional and separate. It lives on the `feat/gpui-native` branch, it is not part of any
release, and nothing changes for people using the regular app. It grows here until it does
everything the Tauri app does. At that point we measure the two again and decide what comes next.

**Why:** on Linux, against the Tauri app, it uses about half the memory and about a third of the
CPU while scrolling, hovering and playing (D1 and D36 in [DECISIONS.md](DECISIONS.md)). On
Windows it would also drop WebView2, which shows up as its own group of processes in Task Manager
(#678).

**Where it stands:** [PARITY.md](PARITY.md) lists everything that is built and everything left.
Testers run it on Windows 10 and 11, macOS and Linux; reports from Windows and macOS help most.

- [Try it](#try-it)
- [What to test](#what-to-test)
- [Build it yourself](#build-it-yourself)
- [Contributing](#contributing)
- [Files in this folder](#files-in-this-folder)

## Try it

### Preview releases

Preview builds are on the [releases page](https://github.com/SimoHypers/limusic/releases), tagged
`native-v…` and marked Pre-release. Download your system's file and install it as the table below
says. When a newer preview comes out, the app offers it in a banner and in Settings, About, then
downloads it, checks its signature, installs it the same way and restarts. A copy that cannot
replace itself (a .deb or .rpm install, macOS in a folder you cannot write to, a test build's loose
folder) links to the download instead.

| System | What to do |
|---|---|
| Windows 10 or 11 (x64) | Run `limusic-native-…-windows-x86_64-setup.exe`. SmartScreen will warn about an unknown app: More info, Run anyway. It installs for your user only, without an admin prompt, and adds Limusic Beta to the Start menu. The sign-in window needs WebView2, which Windows 10 and 11 already have. |
| macOS 15 or later (Apple Silicon) | Open `limusic-native-…-macos-aarch64.dmg` and drag Limusic Native to Applications. It is not signed with an Apple certificate, so run `xattr -dr com.apple.quarantine "/Applications/Limusic Native.app"` once before the first start. |
| Linux (x86_64, glibc 2.39 or newer) | The AppImage updates itself: `chmod +x limusic-native-…-linux-x86_64.AppImage` and run it, from a folder you can write to such as `~/Applications`. It needs libmpv 2 and WebKitGTK 4.1 (for the sign-in window); started without libmpv, it says which package to install. Or install `limusic-native-…-linux-x86_64.deb` (Ubuntu 24.04, Debian 13 or newer: `sudo apt install ./limusic-native-…deb`) or `.rpm` (Fedora 40 or newer: `sudo dnf install ./limusic-native-…rpm`), which bring those libraries with them. A package does not update itself: the app tells you when a new one is out, and you install it the same way. |

### Test builds

Every push to `feat/gpui-native` builds the same installers for Linux, Windows and macOS. Open
[Actions, "Native app"](https://github.com/SimoHypers/limusic/actions/workflows/native.yml), or
["Native app (macOS)"](https://github.com/SimoHypers/limusic/actions/workflows/native-macos.yml) for
a Mac, pick the newest green run, and download your system's file under Artifacts (you need to be
signed in to GitHub): `limusic-native-windows-setup`, `limusic-native-macos` (the .dmg),
`limusic-native-linux` (the AppImage), `limusic-native-linux-deb` or `limusic-native-linux-rpm`. Pull
requests into the branch get their own builds the same way.

These are test builds of every change, before it reaches a preview. An Actions artifact comes as
a zip around the file: unzip it first, then install it as above (the AppImage needs its
`chmod +x` again: the zip drops it). Once a newer preview is out, a test build offers it like a
preview does.

### Before you run it

- **It uses your real Limusic profile:** library, accounts, history, settings. It does not change
  the database format (it is the same as 1.5.0), and settings only it has are saved under their own
  `native_` names, so the regular app keeps working as before.
- **Quit Limusic first.** The two apps never run at the same time: start one while the other is
  open and the open one comes to the front instead.
- **To keep your profile out of it** on Linux, give it a separate folder:
  `XDG_DATA_HOME=$HOME/limusic-native-test LIMUSIC_MULTI=1 ./limusic-native`. You start signed
  out with an empty library.

## What to test

The most useful reports right now are from Windows and macOS. Even "it doesn't open" helps.

1. Does it start? How long until the window shows?
2. Sign in with Google from the account menu at the top right. Does the window open, and do you
   end up signed in?
3. Play a song from Home and from Search. Skip, seek, change the volume.
4. Play a music video (the Song/Video switch on the player view).
5. Media keys and your system's now-playing controls.
6. The window: drag, resize, maximize, minimize, close; on a high-DPI screen, is the text sharp?
7. Anything that looks broken compared with the regular app. [PARITY.md](PARITY.md) says what is
   not built yet, so check there before reporting something as missing.

**Where to report:** in the pull request's conversation, or on Discord. Say your system, the
version from Settings, About (a test build ends in its commit, such as `+22c54427`), your graphics
card, what you did and what happened. Attach the log if something failed:
`limusic-native.log` in

- Windows: `%APPDATA%\com.limusic.desktop\`
- macOS: `~/Library/Application Support/com.limusic.desktop/`
- Linux: `~/.local/share/com.limusic.desktop/`

The log can contain your account name and what you played, so read it before posting it.

## Build it yourself

You need Rust (stable, through [rustup](https://rustup.rs)) and git. The first build takes a while
(about 30 minutes and 7 GB): V8 and GPUI are big.

```bash
git clone https://github.com/SimoHypers/limusic.git
cd limusic
git switch feat/gpui-native
```

Build the sign-in helper from the repo root, then run the app from `native/`. Both land in the same
`target/` folder, which is where the app looks for the helper:

```bash
cargo build -p limusic-login
cd native && cargo run
```

`cargo run` builds the app's own code with light optimisation and every dependency fully optimised
(GPUI unoptimised is too slow to judge). For timings and resource numbers, use
`cargo build --release -p limusic-login` and `cargo run --release` instead.

### Linux

Arch and derivatives:

```bash
sudo pacman -S --needed rustup base-devel mpv webkit2gtk-4.1 libxkbcommon wayland fontconfig freetype2 openssl
```

Ubuntu 24.04, Debian 13 and derivatives:

```bash
sudo apt install build-essential libmpv-dev libwebkit2gtk-4.1-dev libgtk-3-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libssl-dev libdbus-1-dev
```

Fedora (`mpv-devel` comes from RPM Fusion):

```bash
sudo dnf install gcc mpv-devel webkit2gtk4.1-devel libxkbcommon-devel libxkbcommon-x11-devel \
  wayland-devel fontconfig-devel freetype-devel openssl-devel dbus-devel
```

The Vulkan driver for your GPU must be installed (Mesa's on Intel and AMD).

### Windows

1. Install [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
   with "Desktop development with C++", and Rust with the MSVC toolchain (rustup's default there).
2. From the repo root in PowerShell, fetch libmpv and make its import library (it downloads the
   pinned build the releases use and checks its hash):

   ```powershell
   powershell -ExecutionPolicy Bypass -File native\libmpv-windows.ps1
   $env:RUSTFLAGS = "-L native=$PWD\.libmpv"
   ```

3. Build, put `libmpv-2.dll` next to the app, run:

   ```powershell
   cargo build -p limusic-login
   Copy-Item .libmpv\libmpv-2.dll target\debug\
   cd native
   cargo run
   ```

Set `RUSTFLAGS` again in every new terminal: without it the link fails, and a different value
rebuilds everything.

### macOS (Apple Silicon)

1. Install Xcode (the full app, for the Metal shader compiler) and [Homebrew](https://brew.sh).
2. `brew install mpv`
3. Build and run:

   ```bash
   export LIBRARY_PATH="$(brew --prefix)/lib"
   cargo build -p limusic-login
   cd native && cargo run
   ```

### Useful switches

| Variable | What it does |
|---|---|
| `LIMUSIC_MULTI=1` | Lets it start while another Limusic is running (pair it with its own `XDG_DATA_HOME` on Linux) |
| `LIMUSIC_FRAME_PROBE=1` | Logs what each frame costs to build, lay out and paint (D6) |
| `LIMUSIC_PROXY=socks5://host:port` | Sends every request through a proxy for one run |
| `RUST_LOG=...` | The log filter (the default is `info,limusic_native=debug,limusic_core=debug`) |

## Contributing

The work happens in pull requests into `feat/gpui-native`. That branch is merged into `dev` as a
whole once it reaches parity, never piece by piece.

1. **Pick one unchecked item** in [PARITY.md](PARITY.md) and say in the pull request's
   conversation that you're taking it, so two people don't build the same screen.
2. **Branch from `feat/gpui-native`** and open your pull request against it, not `master` or
   `dev`. One item per pull request. If yours builds on another open pull request, say "depends
   on #N" in the description.
3. **Read [SCREENS.md](SCREENS.md) before drawing anything.** It maps each Svelte component to the
   helper that already draws it natively, and lists the rules every screen follows. Most of the
   time a new screen costs is spent rediscovering what that file says.
4. **The design is the Tauri app.** Its Svelte source in `ui/src` is the spec: spacing, type,
   states, transitions. Match it, and do better where something is clearly better (D39).
5. **In the pull request:** which item it is, what you checked and on which system, a cropped
   screenshot next to the Tauri app's for anything visual, and tick the item in PARITY.md.

Rules that hold for every change:

- Engine logic lives in `crates/core`, shared with the Tauri app, and the Tauri app behaves the
  same after your change (D1, D2).
- No hardcoded colours, strings or icons (D7). Colours come from the theme, text goes through
  `t("key")` with the English string added to `ui/src/lib/locales/en.json` (only that file; the
  other languages come from Weblate), icons are HugeIcons exported with `native/icons.mjs`.
- GPUI and GPUI Kit are pinned exactly (D4); both are vendored with a few patches marked
  `LIMUSIC` (D37, D103). Don't bump either one as part of another change. Their online docs describe
  newer versions, so check every API in the pinned source first.
- Go easy on YouTube while testing: a handful of plays, no scripts looping over many videos. If
  YouTube answers "Sign in to confirm you're not a bot", stop; that flag sits on your IP.
- `cargo fmt` and `cargo test`, run inside `native/`, pass before you push. CI runs both, plus
  the three builds.
- Pull requests that bundle several unrelated changes, or that were generated and never run, are
  closed. Using an AI tool is fine; [AGENTS.md](AGENTS.md) is written for it.

New feature ideas that the Tauri app doesn't have go to
[Ideas](https://github.com/SimoHypers/limusic/discussions/categories/ideas), as for the main app.

## Files in this folder

| File | What it is |
|---|---|
| [PARITY.md](PARITY.md) | What is built and what is left, area by area |
| [SCREENS.md](SCREENS.md) | How to build a screen: Svelte to native, the helpers, the rules, lessons learned |
| [DECISIONS.md](DECISIONS.md) | Every design and architecture decision, numbered (the "D" references everywhere) |
| [AGENTS.md](AGENTS.md) | The same rules, written for AI coding tools (Claude Code reads it through `CLAUDE.md`) |
| `src/` | The app. `ui/` holds the screens, `theme.rs` reads the look from the web UI's CSS |
| `vendor/gpui-component` | GPUI Kit 0.9.1 with the tab patches (D37) |
| `vendor/gpui-fast` | GPUI 0.1.15 with the zoom (D103) |
| `assets/` | Fonts (OFL, licences beside them) and HugeIcons exported to SVG (MIT, `LICENSE-HugeIcons.md`) |
| `fonts.py`, `icons.mjs` | Regenerate the fonts and icons from the web UI's packages |
| `libmpv-windows.ps1` | Fetches libmpv for a Windows build |
| `packaging/` | The installers (D87): the AppImage and .deb/.rpm scripts (D129), the Windows setup (NSIS) and the macOS bundle scripts, run by `native.yml` and `native-macos.yml` |
| `build.rs` | Puts the icon into the Windows exe |
